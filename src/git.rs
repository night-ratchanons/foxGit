//! Git backend.
//!
//! * Reading (history, refs, status, diffs) uses libgit2 through `git2` — fast and in-process.
//! * Writing (stage, commit, checkout, merge, fetch/pull/push, stash…) runs the user's `git`
//!   command, so hooks, signing, SSH keys and credential helpers all work exactly as in a terminal.

use git2::{
    BranchType, Delta, DiffOptions, ErrorCode, Oid, Repository, Sort, Status, StatusOptions,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub type Result<T> = std::result::Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct CommitInfo {
    pub oid: Oid,
    pub short: String,
    pub summary: String,
    pub message: String,
    pub author: String,
    pub email: String,
    pub committer: String,
    /// Seconds since epoch.
    pub time: i64,
    /// Offset from UTC in minutes.
    pub offset_min: i32,
    pub parents: Vec<Oid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    Local,
    Remote,
    Tag,
}

#[derive(Clone, Debug)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Clone, Debug)]
pub struct LocalBranch {
    pub name: String,
    pub is_head: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub target: Option<Oid>,
}

#[derive(Clone, Debug)]
pub struct RemoteBranch {
    /// Full short name, e.g. `origin/main`.
    pub name: String,
    pub remote: String,
    pub branch: String,
    pub target: Option<Oid>,
}

#[derive(Clone, Debug)]
pub struct StashInfo {
    pub index: usize,
    pub message: String,
    pub oid: Oid,
}

#[derive(Clone, Debug, Default)]
pub struct Refs {
    pub head_name: Option<String>,
    pub head_detached: bool,
    pub head_oid: Option<Oid>,
    pub locals: Vec<LocalBranch>,
    pub remotes: Vec<RemoteBranch>,
    pub remote_names: Vec<String>,
    /// Fetch URL of each remote (by name).
    pub remote_urls: HashMap<String, String>,
    pub tags: Vec<(String, Oid)>,
    pub stashes: Vec<StashInfo>,
    pub labels: HashMap<Oid, Vec<RefLabel>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChange,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::Added => "A",
            ChangeKind::Modified => "M",
            ChangeKind::Deleted => "D",
            ChangeKind::Renamed => "R",
            ChangeKind::TypeChange => "T",
            ChangeKind::Untracked => "?",
            ChangeKind::Conflicted => "!",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
}

#[derive(Clone, Debug, Default)]
pub struct WorkStatus {
    pub staged: Vec<FileChange>,
    pub unstaged: Vec<FileChange>,
}

impl WorkStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    Hunk,
    Meta,
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    /// Display text (lossy UTF-8, no line ending).
    pub text: String,
    /// Exact bytes of the line without the trailing `\n` (keeps `\r` and non-UTF-8 encodings),
    /// used to build patches for hunk / line staging.
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Hunk {
    /// Index of the `@@` header line in `FileDiff::lines`.
    pub header: usize,
    /// One past the last line of this hunk.
    pub end: usize,
    pub old_start: u32,
    pub new_start: u32,
}

#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    pub hunks: Vec<Hunk>,
    pub old_path: Vec<u8>,
    pub new_path: Vec<u8>,
    pub binary: bool,
    pub truncated: bool,
    pub added: usize,
    pub removed: usize,
    /// Per line: byte ranges of `text` that changed against its paired line (word diff).
    pub words: Vec<Vec<std::ops::Range<usize>>>,
    /// Content signature (same lines → same value): the syntax highlighting cache key.
    pub sig: u64,
    /// Whitespace differences left out of this diff (not the real diff then: no partial staging).
    pub ignore_ws: crate::diffopts::Whitespace,
    /// What happened to the file (libgit2 delta: Added / Untracked / Deleted / Modified …) and
    /// its old / new git file modes (0o100644, 0o100755 …; 0 = absent) — line staging of new
    /// and deleted files needs both (see `partial.rs`).
    pub delta: Option<ChangeKind>,
    pub modes: (u32, u32),
    /// Blob ids of the old / new side when libgit2 knows them (None for a working-copy file it
    /// didn't hash) — the image diff loads and caches by these.
    pub oids: (Option<Oid>, Option<Oid>),
}

impl FileDiff {
    /// Line number (new side) of the first change, for "open in editor".
    pub fn first_new_line(&self) -> Option<usize> {
        let first = self
            .lines
            .iter()
            .position(|l| l.kind == LineKind::Added || l.kind == LineKind::Removed)?;
        self.lines[first..]
            .iter()
            .chain(self.lines[..first].iter().rev())
            .find_map(|l| l.new_no)
            .map(|n| n as usize)
    }

    pub fn hunk_of(&self, line: usize) -> Option<usize> {
        self.hunks
            .iter()
            .position(|h| line > h.header && line < h.end)
    }

    /// Build a patch containing only the selected changed lines of the given hunks.
    ///
    /// * forward (stage): unselected `-` lines become context, unselected `+` lines are dropped.
    /// * reverse (unstage / discard): unselected `+` lines become context, unselected `-` are dropped.
    ///
    /// Returns `None` when nothing would change. Apply with `git apply --recount`.
    pub fn build_patch(
        &self,
        hunks: &[usize],
        selected: &dyn Fn(usize) -> bool,
        reverse: bool,
    ) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(b"diff --git a/");
        out.extend_from_slice(&self.old_path);
        out.extend_from_slice(b" b/");
        out.extend_from_slice(&self.new_path);
        out.extend_from_slice(b"\n--- a/");
        out.extend_from_slice(&self.old_path);
        out.extend_from_slice(b"\n+++ b/");
        out.extend_from_slice(&self.new_path);
        out.push(b'\n');

        let mut any = false;
        for &hi in hunks {
            let Some(h) = self.hunks.get(hi) else {
                continue;
            };
            let mut body: Vec<u8> = Vec::new();
            let (mut old_n, mut new_n, mut changes) = (0u32, 0u32, 0usize);
            let mut last_emitted = false;
            for (i, l) in (h.header + 1..h.end).zip(&self.lines[h.header + 1..h.end]) {
                let emit: Option<u8> = match l.kind {
                    LineKind::Context => Some(b' '),
                    LineKind::Added if selected(i) => Some(b'+'),
                    LineKind::Removed if selected(i) => Some(b'-'),
                    LineKind::Added => reverse.then_some(b' '),
                    LineKind::Removed => (!reverse).then_some(b' '),
                    LineKind::Meta => {
                        // "\ No newline at end of file" belongs to the line before it
                        if last_emitted {
                            body.extend_from_slice(b"\\ No newline at end of file\n");
                        }
                        continue;
                    }
                    LineKind::Hunk => None,
                };
                last_emitted = emit.is_some();
                if let Some(c) = emit {
                    match c {
                        b' ' => {
                            old_n += 1;
                            new_n += 1;
                        }
                        b'+' => {
                            new_n += 1;
                            changes += 1;
                        }
                        _ => {
                            old_n += 1;
                            changes += 1;
                        }
                    }
                    body.push(c);
                    body.extend_from_slice(&l.raw);
                    body.push(b'\n');
                }
            }
            if changes == 0 {
                continue;
            }
            any = true;
            out.extend_from_slice(
                format!(
                    "@@ -{},{} +{},{} @@\n",
                    h.old_start, old_n, h.new_start, new_n
                )
                .as_bytes(),
            );
            out.extend_from_slice(&body);
        }
        any.then_some(out)
    }
}

/// Which diff the user is looking at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    Commit { oid: Oid, path: String },
    Staged { path: String },
    Unstaged { path: String },
}

const MAX_DIFF_LINES: usize = 30_000;

fn delta_kind(d: Delta) -> ChangeKind {
    match d {
        Delta::Added => ChangeKind::Added,
        Delta::Untracked => ChangeKind::Untracked,
        Delta::Deleted => ChangeKind::Deleted,
        Delta::Renamed => ChangeKind::Renamed,
        Delta::Typechange => ChangeKind::TypeChange,
        Delta::Conflicted => ChangeKind::Conflicted,
        _ => ChangeKind::Modified,
    }
}

// ---------------------------------------------------------------------------
// Repository wrapper
// ---------------------------------------------------------------------------

pub struct Repo {
    pub repo: Repository,
    pub workdir: PathBuf,
}

impl Repo {
    pub fn open(path: &Path) -> Result<Self> {
        let repo = Repository::discover(path).map_err(e)?;
        let workdir = repo
            .workdir()
            .ok_or_else(|| "Bare repositories are not supported".to_string())?
            .to_path_buf();
        Ok(Self { repo, workdir })
    }

    pub fn name(&self) -> String {
        self.workdir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| self.workdir.display().to_string())
    }

    /// Load up to `limit` commits reachable from all branches, remotes and tags,
    /// in topological + date order (newest first).
    pub fn commits(&self, limit: usize) -> Result<Vec<CommitInfo>> {
        let mut walk = self.repo.revwalk().map_err(e)?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(e)?;
        // HEAD may be unborn (new repo) or detached; branches/tags are pushed below anyway.
        let _ = walk.push_head();
        let _ = walk.push_glob("refs/heads/*");
        let _ = walk.push_glob("refs/remotes/*");
        let _ = walk.push_glob("refs/tags/*");

        let mut out = Vec::with_capacity(limit.min(4096));
        for oid in walk {
            if out.len() >= limit {
                break;
            }
            let oid = match oid {
                Ok(o) => o,
                Err(_) => continue,
            };
            let c = match self.repo.find_commit(oid) {
                Ok(c) => c,
                Err(_) => continue, // e.g. a tag pointing at a tree/blob
            };
            let author = c.author();
            let committer = c.committer();
            let message = c.message().unwrap_or("").to_string();
            let summary = message.lines().next().unwrap_or("").to_string();
            out.push(CommitInfo {
                oid,
                short: oid.to_string()[..7].to_string(),
                summary,
                message,
                author: author.name().unwrap_or("").to_string(),
                email: author.email().unwrap_or("").to_string(),
                committer: committer.name().unwrap_or("").to_string(),
                time: author.when().seconds(),
                offset_min: author.when().offset_minutes(),
                parents: c.parent_ids().collect(),
            });
        }
        Ok(out)
    }

    pub fn refs(&mut self) -> Result<Refs> {
        let mut refs = Refs::default();

        match self.repo.head() {
            Ok(h) => {
                refs.head_oid = h.target();
                refs.head_detached = self.repo.head_detached().unwrap_or(false);
                refs.head_name = h.shorthand().ok().map(|s| s.to_string());
            }
            Err(_) => {
                // Unborn branch: read the symbolic name from HEAD.
                if let Ok(r) = self.repo.find_reference("HEAD") {
                    if let Ok(Some(t)) = r.symbolic_target() {
                        refs.head_name = Some(t.trim_start_matches("refs/heads/").to_string());
                    }
                }
            }
        }

        if let Some(oid) = refs.head_oid {
            if refs.head_detached {
                refs.labels.entry(oid).or_default().push(RefLabel {
                    name: "HEAD".into(),
                    kind: RefKind::Head,
                });
            }
        }

        for b in self.repo.branches(Some(BranchType::Local)).map_err(e)? {
            let (b, _) = b.map_err(e)?;
            let name = b.name().ok().flatten().unwrap_or("").to_string();
            let target = b.get().target();
            let is_head = b.is_head();
            let (upstream, ahead, behind) = match b.upstream() {
                Ok(up) => {
                    let up_name = up.name().ok().flatten().map(|s| s.to_string());
                    let (a, bh) = match (target, up.get().target()) {
                        (Some(l), Some(u)) => self.repo.graph_ahead_behind(l, u).unwrap_or((0, 0)),
                        _ => (0, 0),
                    };
                    (up_name, a, bh)
                }
                Err(_) => (None, 0, 0),
            };
            if let Some(t) = target {
                refs.labels.entry(t).or_default().push(RefLabel {
                    name: name.clone(),
                    kind: if is_head {
                        RefKind::Head
                    } else {
                        RefKind::Local
                    },
                });
            }
            refs.locals.push(LocalBranch {
                name,
                is_head,
                upstream,
                ahead,
                behind,
                target,
            });
        }

        for b in self.repo.branches(Some(BranchType::Remote)).map_err(e)? {
            let (b, _) = b.map_err(e)?;
            let name = b.name().ok().flatten().unwrap_or("").to_string();
            if name.ends_with("/HEAD") {
                continue;
            }
            let target = b.get().target();
            let (remote, branch) = match name.split_once('/') {
                Some((r, br)) => (r.to_string(), br.to_string()),
                None => (String::new(), name.clone()),
            };
            if let Some(t) = target {
                refs.labels.entry(t).or_default().push(RefLabel {
                    name: name.clone(),
                    kind: RefKind::Remote,
                });
            }
            refs.remotes.push(RemoteBranch {
                name,
                remote,
                branch,
                target,
            });
        }

        if let Ok(names) = self.repo.remotes() {
            refs.remote_names = names
                .iter()
                .flatten()
                .flatten()
                .map(|s| s.to_string())
                .collect();
        }
        for name in &refs.remote_names {
            if let Some(url) = self
                .repo
                .find_remote(name)
                .ok()
                .and_then(|r| r.url().ok().map(String::from))
            {
                refs.remote_urls.insert(name.clone(), url);
            }
        }

        let mut tags = Vec::new();
        let _ = self.repo.tag_foreach(|oid, name| {
            let name = String::from_utf8_lossy(name)
                .trim_start_matches("refs/tags/")
                .to_string();
            tags.push((name, oid));
            true
        });
        for (name, oid) in tags {
            // Peel annotated tags to the commit they point at.
            let target = self
                .repo
                .find_object(oid, None)
                .and_then(|o| o.peel_to_commit())
                .map(|c| c.id())
                .unwrap_or(oid);
            refs.labels.entry(target).or_default().push(RefLabel {
                name: name.clone(),
                kind: RefKind::Tag,
            });
            refs.tags.push((name, target));
        }
        refs.tags.sort_by(|a, b| b.0.cmp(&a.0));

        let mut stashes = Vec::new();
        let _ = self.repo.stash_foreach(|i, msg, oid| {
            stashes.push(StashInfo {
                index: i,
                message: msg.to_string(),
                oid: *oid,
            });
            true
        });
        refs.stashes = stashes;

        // Keep HEAD branch first, then local, remote, tags.
        for v in refs.labels.values_mut() {
            v.sort_by_key(|l| match l.kind {
                RefKind::Head => 0,
                RefKind::Local => 1,
                RefKind::Remote => 2,
                RefKind::Tag => 3,
            });
        }
        Ok(refs)
    }

    pub fn status(&self) -> Result<WorkStatus> {
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .include_ignored(false)
            .renames_head_to_index(false);
        let statuses = self.repo.statuses(Some(&mut opts)).map_err(e)?;
        let mut ws = WorkStatus::default();
        for s in statuses.iter() {
            let path = match s.path() {
                Ok(p) => p.to_string(),
                Err(_) => String::from_utf8_lossy(s.path_bytes()).to_string(),
            };
            let st = s.status();
            if st.contains(Status::CONFLICTED) {
                ws.unstaged.push(FileChange {
                    path,
                    kind: ChangeKind::Conflicted,
                });
                continue;
            }
            let staged = if st.contains(Status::INDEX_NEW) {
                Some(ChangeKind::Added)
            } else if st.contains(Status::INDEX_MODIFIED) {
                Some(ChangeKind::Modified)
            } else if st.contains(Status::INDEX_DELETED) {
                Some(ChangeKind::Deleted)
            } else if st.contains(Status::INDEX_RENAMED) {
                Some(ChangeKind::Renamed)
            } else if st.contains(Status::INDEX_TYPECHANGE) {
                Some(ChangeKind::TypeChange)
            } else {
                None
            };
            let unstaged = if st.contains(Status::WT_NEW) {
                Some(ChangeKind::Untracked)
            } else if st.contains(Status::WT_MODIFIED) {
                Some(ChangeKind::Modified)
            } else if st.contains(Status::WT_DELETED) {
                Some(ChangeKind::Deleted)
            } else if st.contains(Status::WT_RENAMED) {
                Some(ChangeKind::Renamed)
            } else if st.contains(Status::WT_TYPECHANGE) {
                Some(ChangeKind::TypeChange)
            } else {
                None
            };
            if let Some(k) = staged {
                ws.staged.push(FileChange {
                    path: path.clone(),
                    kind: k,
                });
            }
            if let Some(k) = unstaged {
                ws.unstaged.push(FileChange { path, kind: k });
            }
        }
        ws.staged.sort_by(|a, b| a.path.cmp(&b.path));
        ws.unstaged.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(ws)
    }

    /// Files changed by a commit (compared with its first parent).
    pub fn commit_files(&self, oid: Oid) -> Result<Vec<FileChange>> {
        let commit = self.repo.find_commit(oid).map_err(e)?;
        let tree = commit.tree().map_err(e)?;
        let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
        let mut diff = self
            .repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
            .map_err(e)?;
        let _ = diff.find_similar(None);
        let mut files = Vec::new();
        for d in diff.deltas() {
            let kind = match d.status() {
                Delta::Added => ChangeKind::Added,
                Delta::Deleted => ChangeKind::Deleted,
                Delta::Renamed => ChangeKind::Renamed,
                Delta::Typechange => ChangeKind::TypeChange,
                _ => ChangeKind::Modified,
            };
            let file = if kind == ChangeKind::Deleted {
                d.old_file()
            } else {
                d.new_file()
            };
            let path = file
                .path()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            files.push(FileChange { path, kind });
        }
        Ok(files)
    }

    /// The exact diff (whitespace included) — what partial staging needs.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn diff(&self, target: &DiffTarget, context_lines: u32) -> Result<FileDiff> {
        self.diff_with(target, context_lines, crate::diffopts::Whitespace::Exact)
    }

    /// [`Repo::diff`] leaving out the given whitespace differences.
    pub fn diff_with(
        &self,
        target: &DiffTarget,
        context_lines: u32,
        ws: crate::diffopts::Whitespace,
    ) -> Result<FileDiff> {
        let mut opts = DiffOptions::new();
        opts.context_lines(context_lines);
        ws.apply(&mut opts);
        let diff = match target {
            DiffTarget::Commit { oid, path } => {
                opts.pathspec(path).disable_pathspec_match(true);
                let commit = self.repo.find_commit(*oid).map_err(e)?;
                let tree = commit.tree().map_err(e)?;
                let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
                self.repo
                    .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), Some(&mut opts))
                    .map_err(e)?
            }
            DiffTarget::Staged { path } => {
                opts.pathspec(path).disable_pathspec_match(true);
                let head_tree = self.repo.head().ok().and_then(|h| h.peel_to_tree().ok());
                self.repo
                    .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))
                    .map_err(e)?
            }
            DiffTarget::Unstaged { path } => {
                opts.pathspec(path)
                    .disable_pathspec_match(true)
                    .include_untracked(true)
                    .recurse_untracked_dirs(true)
                    .show_untracked_content(true);
                self.repo
                    .diff_index_to_workdir(None, Some(&mut opts))
                    .map_err(e)?
            }
        };
        let mut fd = Self::to_file_diff(&diff)?;
        fd.ignore_ws = ws;
        Ok(fd)
    }

    /// A libgit2 diff (one file) → `FileDiff`: lines, hunks, word ranges; capped at
    /// `MAX_DIFF_LINES` (`truncated`). Also used for tree-to-tree diffs (Compare).
    pub fn to_file_diff(diff: &git2::Diff<'_>) -> Result<FileDiff> {
        let mut fd = FileDiff::default();
        let mut stopped = false;
        let res = diff.print(git2::DiffFormat::Patch, |delta, hunk, line| {
            if delta.flags().is_binary() {
                fd.binary = true;
            }
            if fd.old_path.is_empty() {
                let path_bytes =
                    |f: git2::DiffFile| f.path_bytes().map(|b| b.to_vec()).unwrap_or_default();
                fd.old_path = path_bytes(delta.old_file());
                fd.new_path = path_bytes(delta.new_file());
                fd.delta = Some(delta_kind(delta.status()));
                fd.modes = (
                    u32::from(delta.old_file().mode()),
                    u32::from(delta.new_file().mode()),
                );
                let id = |f: git2::DiffFile| Some(f.id()).filter(|o| !o.is_zero());
                fd.oids = (id(delta.old_file()), id(delta.new_file()));
            }
            if fd.lines.len() >= MAX_DIFF_LINES {
                stopped = true;
                return false;
            }
            let content = line.content();
            let raw = content.strip_suffix(b"\n").unwrap_or(content).to_vec();
            let mut text = String::from_utf8_lossy(&raw)
                .trim_end_matches('\r')
                .to_string();
            let kind = match line.origin() {
                '+' => {
                    fd.added += 1;
                    LineKind::Added
                }
                '-' => {
                    fd.removed += 1;
                    LineKind::Removed
                }
                ' ' => LineKind::Context,
                'H' => {
                    if let Some(h) = hunk {
                        if let Some(last) = fd.hunks.last_mut() {
                            last.end = fd.lines.len();
                        }
                        fd.hunks.push(Hunk {
                            header: fd.lines.len(),
                            end: fd.lines.len() + 1,
                            old_start: h.old_start(),
                            new_start: h.new_start(),
                        });
                    }
                    LineKind::Hunk
                }
                'F' => {
                    // File header ("diff --git ...", "index ...") — not shown.
                    return true;
                }
                'B' => {
                    fd.binary = true;
                    return true;
                }
                '=' | '>' | '<' => {
                    text = "\\ No newline at end of file".into();
                    LineKind::Meta
                }
                _ => LineKind::Meta,
            };
            fd.lines.push(DiffLine {
                kind,
                old_no: line.old_lineno(),
                new_no: line.new_lineno(),
                text,
                raw,
            });
            true
        });
        if let Some(last) = fd.hunks.last_mut() {
            last.end = fd.lines.len();
        }
        fd.words = crate::wordiff::for_lines(&fd.lines);
        fd.sig = crate::highlight::diff_sig(&fd);
        if let Err(err) = res {
            if !stopped {
                return Err(e(err));
            }
        }
        fd.truncated = stopped;
        Ok(fd)
    }

    pub fn is_head_unborn(&self) -> bool {
        matches!(self.repo.head(), Err(err) if err.code() == ErrorCode::UnbornBranch || err.code() == ErrorCode::NotFound)
    }

    /// Last commit message (for "amend").
    pub fn head_message(&self) -> Option<String> {
        self.repo
            .head()
            .ok()?
            .peel_to_commit()
            .ok()?
            .message()
            .ok()
            .map(|s| s.trim_end().to_string())
    }
}

// ---------------------------------------------------------------------------
// Git CLI (write operations)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub ok: bool,
    pub text: String,
}

/// The line of a failed git command's output that says what went wrong: its first `fatal:`,
/// else its first `error:` line, else the first line that isn't the echoed `$ git …` command or
/// progress — a clone that fails starts with "Cloning into 'x'…", which reads like it's working.
pub fn failure_line(text: &str) -> &str {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let progress = |l: &str| {
        let l = l.strip_prefix("remote: ").unwrap_or(l);
        [
            "Cloning into",
            "Enumerating objects",
            "Counting objects",
            "Compressing objects",
            "Total ",
            "Receiving objects",
            "Resolving deltas",
            "Updating files",
            "Filtering content",
        ]
        .iter()
        .any(|p| l.starts_with(p))
    };
    lines()
        .find(|l| l.starts_with("fatal:"))
        .or_else(|| lines().find(|l| l.starts_with("error:")))
        .or_else(|| lines().find(|l| !l.starts_with("$ ") && !progress(l)))
        .unwrap_or("failed")
}

/// Run `git <args>` inside `dir`, optionally feeding `stdin`.
/// Split a command line like a shell does (quotes, backslash escapes), for the Git console.
pub fn split_args(s: &str) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\'' | '"') => {
                quote = Some(c);
                have = true;
            }
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (_, '\\') => match chars.next() {
                Some(n) => cur.push(n),
                None => return Err("A line can't end with \\".into()),
            },
            (None, c) if c.is_whitespace() => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            (_, c) => {
                cur.push(c);
                have = true;
            }
        }
    }
    if quote.is_some() {
        return Err("A quote isn't closed".into());
    }
    if have {
        out.push(cur);
    }
    Ok(out)
}

pub fn run_git(dir: &Path, args: &[String], stdin: Option<&[u8]>) -> CmdOutput {
    run_git_ext(dir, args, stdin, false)
}

/// `background = true` for automatic jobs (auto-fetch): credential prompts are answered from
/// the session cache only and never pop up a dialog.
pub fn run_git_ext(
    dir: &Path,
    args: &[String],
    stdin: Option<&[u8]>,
    background: bool,
) -> CmdOutput {
    let mut cmd = Command::new("git");
    // Signed in to GitHub? HTTPS remotes on github.com use that account's token.
    // (`-c` options must come before the subcommand.)
    if let Some((pre, env)) = crate::github::git_credential() {
        cmd.args(pre).envs(env);
    }
    // Started from Finder / a launcher: use the login shell's PATH so hooks, gpg, git-lfs and
    // credential helpers resolve like in a terminal (also picks Homebrew's git if present).
    if let Some(path) = crate::shellenv::path() {
        cmd.env("PATH", path);
    }
    cmd.current_dir(dir)
        .args(args)
        // Never block waiting for a password prompt in a terminal we don't have.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .envs(crate::askpass::child_env(background))
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return CmdOutput {
                ok: false,
                text: format!("Could not run git: {err}\nIs Git installed and on your PATH?"),
            }
        }
    };
    if let Some(input) = stdin {
        use std::io::Write;
        if let Some(mut s) = child.stdin.take() {
            let _ = s.write_all(input);
        }
    }
    match child.wait_with_output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            CmdOutput {
                ok: out.status.success(),
                text: text.trim_end().to_string(),
            }
        }
        Err(err) => CmdOutput {
            ok: false,
            text: err.to_string(),
        },
    }
}

fn git_at(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> CmdOutput {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    run_git(dir, &args, stdin)
}

/// `Op::AgentFinish`: see there.
fn agent_finish(
    dir: &Path,
    worktree: &str,
    branch: &str,
    message: &str,
    land: Option<&str>,
    merge: Option<&str>,
    push: bool,
) -> CmdOutput {
    let mut log: Vec<String> = Vec::new();
    let fail = |mut log: Vec<String>, e: String| {
        log.push(e);
        CmdOutput {
            ok: false,
            text: log.join("\n"),
        }
    };
    // what the agent left uncommitted
    if !worktree.is_empty() {
        let wt = Path::new(worktree);
        let st = git_at(wt, &["status", "--porcelain"], None);
        if st.ok && !st.text.trim().is_empty() {
            let add = git_at(wt, &["add", "-A"], None);
            if !add.ok {
                return fail(log, add.text);
            }
            let c = git_at(wt, &["commit", "-q", "-F", "-"], Some(message.as_bytes()));
            if !c.ok {
                return fail(log, c.text);
            }
            log.push("Committed the agent's last changes.".into());
        }
    }
    let mut src = branch.to_string();
    let mut moved = false;
    for (target, ff) in [(land, true), (merge, false)] {
        let Some(target) = target.map(str::trim).filter(|t| !t.is_empty() && *t != src) else {
            continue;
        };
        match merge_into(dir, &src, target, ff, push) {
            Ok(line) => log.push(line),
            Err(e) => return fail(log, e),
        }
        if push {
            match push_branch(dir, target) {
                Ok(line) => log.push(line),
                Err(e) => return fail(log, e),
            }
        }
        src = target.to_string();
        moved = true;
    }
    if push && !moved {
        match push_branch(dir, &src) {
            Ok(line) => log.push(line),
            Err(e) => return fail(log, e),
        }
    }
    CmdOutput {
        ok: true,
        text: log.join("\n"),
    }
}

/// A repository's main working tree (its `.git` is a folder) — an agent's copy is a linked
/// worktree, whose `.git` is a file.
pub fn is_main_worktree(dir: &str) -> bool {
    Path::new(dir).join(".git").is_dir()
}

/// Whether the local branch `target` has every commit of the local branch `branch` (libgit2).
pub fn branch_contains(repo: &Path, target: &str, branch: &str) -> bool {
    let Ok(r) = git2::Repository::open(repo) else {
        return false;
    };
    let id = |name: &str| r.refname_to_id(&format!("refs/heads/{name}")).ok();
    match (id(target), id(branch)) {
        (Some(t), Some(b)) => t == b || r.graph_descendant_of(t, b).unwrap_or(false),
        _ => false,
    }
}

/// Where a local branch is checked out (main folder or a linked worktree), if anywhere.
fn checked_out_at(dir: &Path, branch: &str) -> Option<PathBuf> {
    let out = git_at(dir, &["worktree", "list", "--porcelain"], None);
    if !out.ok {
        return None;
    }
    let want = format!("branch refs/heads/{branch}");
    let mut path = None;
    for line in out.text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if line == want {
            return path;
        }
    }
    None
}

/// Merge `src` into the local branch `target` (made from `<remote>/<target>` when there's
/// only that). `ff`: a fast-forward when `target` hasn't moved since (the commits look made
/// right on it). `sync`: fetch first and catch `target` up with its upstream when it's only
/// behind (so the push after is a fast-forward). A failed merge is undone.
fn merge_into(dir: &Path, src: &str, target: &str, ff: bool, sync: bool) -> Result<String> {
    let local = format!("refs/heads/{target}");
    if !git_at(dir, &["rev-parse", "--verify", "-q", &local], None).ok {
        let pattern = format!("refs/remotes/*/{target}");
        let r = git_at(
            dir,
            &["for-each-ref", "--format=%(refname:short)", &pattern],
            None,
        );
        let Some(remote_ref) = r.text.lines().next().filter(|l| r.ok && !l.is_empty()) else {
            return Err(format!("There's no branch {target} to merge into."));
        };
        let b = git_at(dir, &["branch", "-q", "--track", target, remote_ref], None);
        if !b.ok {
            return Err(b.text);
        }
    }
    let (place, temp) = match checked_out_at(dir, target) {
        Some(p) => (p, None),
        None => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0);
            let tmp =
                std::env::temp_dir().join(format!("foxgit-merge-{}-{nanos}", std::process::id()));
            let tmp_s = tmp.display().to_string();
            // LFS files stay pointers in the throw-away copy (nothing is downloaded)
            let lfs = !git_at(dir, &["config", "--get", "filter.lfs.process"], None)
                .text
                .trim()
                .is_empty();
            let mut args = Vec::new();
            if lfs {
                args.extend([
                    "-c",
                    "filter.lfs.smudge=git-lfs smudge --skip -- %f",
                    "-c",
                    "filter.lfs.process=git-lfs filter-process --skip",
                ]);
            }
            args.extend(["worktree", "add", "-q", &tmp_s, target]);
            let add = git_at(dir, &args, None);
            if !add.ok {
                return Err(add.text);
            }
            (tmp.clone(), Some(tmp))
        }
    };
    let result = (|| {
        if sync {
            let up = git_at(&place, &["rev-parse", "--abbrev-ref", "@{upstream}"], None);
            if up.ok {
                let remote = git_at(
                    &place,
                    &["config", "--get", &format!("branch.{target}.remote")],
                    None,
                );
                let remote = remote.text.trim();
                if !remote.is_empty() && remote != "." {
                    let f = git_at(&place, &["fetch", "-q", remote], None);
                    if !f.ok {
                        return Err(format!("Couldn't fetch {remote}:\n{}", f.text));
                    }
                }
                let lr = git_at(
                    &place,
                    &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
                    None,
                );
                let mut it = lr.text.split_whitespace().map(|n| n.parse::<u64>().ok());
                if let (Some(Some(0)), Some(Some(behind))) = (it.next(), it.next()) {
                    if behind > 0 {
                        let m = git_at(&place, &["merge", "-q", "--ff-only", "@{upstream}"], None);
                        if !m.ok {
                            return Err(format!(
                                "Couldn't bring {target} up to date with {}:\n{}",
                                up.text.trim(),
                                m.text
                            ));
                        }
                    }
                }
            }
        }
        let fast = ff && git_at(&place, &["merge-base", "--is-ancestor", "HEAD", src], None).ok;
        let m = if fast {
            git_at(&place, &["merge", "-q", "--ff-only", src], None)
        } else {
            let msg = format!("Merge {src} into {target}");
            git_at(&place, &["merge", "-q", "--no-ff", "-m", &msg, src], None)
        };
        if !m.ok {
            // undo only a merge that started (a refused one changed nothing)
            if git_at(&place, &["rev-parse", "-q", "--verify", "MERGE_HEAD"], None).ok {
                let _ = git_at(&place, &["merge", "--abort"], None);
            }
            return Err(format!(
                "Couldn't merge {src} into {target} — the merge was undone:\n{}",
                m.text
            ));
        }
        Ok(if fast {
            format!("Put {src}'s commits on {target}.")
        } else {
            format!("Merged {src} into {target}.")
        })
    })();
    if let Some(tmp) = temp {
        let tmp_s = tmp.display().to_string();
        let _ = git_at(dir, &["worktree", "remove", "--force", &tmp_s], None);
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = git_at(dir, &["worktree", "prune"], None);
    }
    result
}

/// Push a local branch to its upstream, else (no upstream yet) to `origin` / the only remote
/// with `-u`.
fn push_branch(dir: &Path, branch: &str) -> Result<String> {
    let cfg = |key: &str| {
        git_at(
            dir,
            &["config", "--get", &format!("branch.{branch}.{key}")],
            None,
        )
        .text
        .trim()
        .to_string()
    };
    let (remote, merge) = (cfg("remote"), cfg("merge"));
    let (out, remote) = if !remote.is_empty() && remote != "." && !merge.is_empty() {
        let spec = format!("refs/heads/{branch}:{merge}");
        (git_at(dir, &["push", "-q", &remote, &spec], None), remote)
    } else {
        let list = git_at(dir, &["remote"], None).text;
        let names: Vec<&str> = list
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let Some(r) = names
            .iter()
            .find(|n| **n == "origin")
            .or(names.first())
            .map(|r| r.to_string())
        else {
            return Err(format!("There's no remote to push {branch} to."));
        };
        (git_at(dir, &["push", "-q", "-u", &r, branch], None), r)
    };
    if out.ok {
        Ok(format!("Pushed {branch} to {remote}."))
    } else {
        Err(format!("Couldn't push {branch} to {remote}:\n{}", out.text))
    }
}

/// A write operation, executed on a background thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Stage(Vec<String>),
    StageAll,
    Unstage {
        paths: Vec<String>,
        unborn: bool,
    },
    UnstageAll {
        unborn: bool,
    },
    Discard {
        tracked: Vec<String>,
        untracked: Vec<String>,
    },
    /// Put one file of the working copy back to its version in `source` (a commit), leaving
    /// the index alone: `git restore --source=<source> --worktree -- <path>`.
    RestoreFile {
        source: String,
        path: String,
    },
    Commit {
        message: String,
        amend: bool,
        push: bool,
        /// Push with `-u <remote> <branch>` (the branch has no upstream yet).
        upstream: Option<(String, String)>,
        /// Skip hooks, sign-off, sign, author (commit box Options ▾).
        opts: crate::wc::CommitOpts,
    },
    Checkout(String),
    CheckoutRemote {
        remote_branch: String,
        local: String,
    },
    CheckoutCommit(String),
    CreateBranch {
        name: String,
        start: Option<String>,
        checkout: bool,
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    Merge(String),
    Rebase(String),
    Fetch,
    Pull {
        rebase: bool,
    },
    /// The status bar's Sync: pull the tracked branch in (merge), then push — one job; a pull
    /// that stops (a conflict) doesn't push.
    Sync {
        pull: bool,
        push: bool,
    },
    Push {
        set_upstream: Option<(String, String)>,
        force: bool,
    },
    /// Push `local` to `remote_branch` on `remote` (picked in the Push dialog).
    PushTo {
        remote: String,
        local: String,
        remote_branch: String,
        set_upstream: bool,
        force: bool,
    },
    CreateTag {
        name: String,
        commit: String,
    },
    DeleteTag(String),
    ResetTo {
        commit: String,
        mode: String,
    },
    Revert(String),
    CherryPick(String),
    RemoteAdd {
        name: String,
        url: String,
        fetch: bool,
    },
    /// Rename and/or change the URL of a remote.
    RemoteEdit {
        name: String,
        new_name: Option<String>,
        url: Option<String>,
    },
    RemoteRemove(String),
    /// Bring an agent's work in: commit what's uncommitted in its worktree, then merge (or
    /// squash) its branch into the current branch of the main repository.
    AgentMerge {
        worktree: String,
        branch: String,
        message: String,
        commit_first: bool,
        squash: bool,
    },
    /// The finish a chat was started with (ClickUp's start bar): commit what's uncommitted in
    /// the agent's worktree, put its branch onto `land` ("work right on [branch]" —
    /// fast-forward when it can) and / or merge it (or `land`) into `merge`, each wherever
    /// that branch is checked out, else in a throw-away worktree; push what changed when
    /// `push`. A conflict undoes that merge and stops — nothing is left half-merged.
    AgentFinish {
        worktree: String,
        branch: String,
        message: String,
        land: Option<String>,
        merge: Option<String>,
        push: bool,
    },
    /// Commit what's uncommitted in an agent's worktree, then push its branch with upstream.
    AgentPush {
        worktree: String,
        branch: String,
        remote: String,
        message: String,
        commit_first: bool,
        /// Push onto this branch of the remote (a pull request's head) instead of a branch of
        /// the same name.
        dest: Option<String>,
    },
    /// Bring the base branch's new commits into an agent's worktree (`git merge <base>`).
    AgentSync {
        worktree: String,
        base: String,
    },
    /// Put an agent's worktree back to a checkpoint: `head` = its HEAD then, `snapshot` = a
    /// commit of everything in the worktree then (including uncommitted and new files).
    AgentRestore {
        worktree: String,
        head: String,
        snapshot: String,
    },
    /// Delete an agent's worktree (and its branch).
    AgentCleanup {
        worktree: String,
        branch: String,
        delete_branch: bool,
    },
    /// A command typed in the Git console (`git <args>`).
    Raw(Vec<String>),
    /// `git rebase -i <base>` with this todo (`{MSG0}` … = files holding `messages`).
    RebaseInteractive {
        base: String,
        todo: String,
        messages: Vec<String>,
    },
    /// New message for HEAD only (`commit --amend --only`: staged changes stay staged).
    AmendMessage(String),
    /// Staged hunks into the commits that last touched their lines (`absorb::run`).
    Absorb(Box<crate::absorb::Plan>),
    /// `git bisect start [<bad> [<good>…]]`; good ones without a bad one are marked after.
    BisectStart {
        bad: Option<String>,
        good: Vec<String>,
    },
    /// `git bisect <term> [<commit>]` (term = bad / good / skip or the session's own words).
    BisectMark {
        term: String,
        commit: Option<String>,
    },
    BisectReset,
    /// `git bisect run sh -c <command>`.
    BisectRun(String),
    /// Recreate deleted branches at their old tips (Undo).
    RestoreBranches(Vec<(String, String)>),
    /// Delete several local branches (`-D`: squash-merged ones aren't "merged" to git).
    DeleteBranches(Vec<String>),
    /// Delete branches on a remote.
    DeleteRemoteBranches {
        remote: String,
        names: Vec<String>,
    },
    /// Restack stacked pull requests: rebase the commits of `top` after `upstream` onto `onto`
    /// with `--update-refs` (local branches in between move along), then force-push `push` with
    /// lease. Ends on `top`.
    Restack {
        remote: String,
        top: String,
        onto: String,
        upstream: String,
        /// Fetch this pull request's head first (a merged parent whose branch may be gone).
        fetch_pr: Option<u64>,
        /// Local branches to create from the remote's first.
        create: Vec<String>,
        push: Vec<String>,
    },
    /// Fetch pull request `number` from GitHub into the local branch `pr/<number>` and switch to it.
    CheckoutPr {
        remote: String,
        number: u64,
        /// The local `pr/<number>` branch already exists (then it is fast-forwarded).
        exists: bool,
    },
    /// Resolve conflicted files with one side as a whole (`ours` or `theirs`) and mark them resolved.
    ResolveWith {
        paths: Vec<String>,
        theirs: bool,
    },
    /// Mark conflicted files as resolved (`git add`).
    MarkResolved(Vec<String>),
    /// Resolve one file in the external merge tool git is set up with.
    MergeTool(String),
    /// Continue the merge / rebase / cherry-pick / revert in progress.
    Continue(Sequence),
    /// Abort the merge / rebase / cherry-pick / revert in progress.
    Abort(Sequence),
    /// Repository-local `user.name` / `user.email` (empty = leave unchanged).
    SetIdentity {
        name: String,
        email: String,
    },
    /// A branch dropped on a branch: checkout + merge, or rebase a branch that isn't checked out.
    BranchDrop(crate::branchdnd::DropOp),
    /// Commit signing settings (`git config`), or an SSH allowed signer added.
    Signing(crate::signing::SignOp),
    /// Stage / unstage / discard part of a file (hunks or individual lines).
    ApplyPatch {
        patch: Vec<u8>,
        cached: bool,
        reverse: bool,
        zero_context: bool,
        label: String,
    },
    /// Submodule commands (submodule.rs).
    Submodule(crate::submodule::SubOp),
    /// Git LFS commands (lfs.rs).
    Lfs(crate::lfs::LfsOp),
    /// Sparse checkout / shallow history (sparse.rs).
    Sparse(crate::sparse::SparseOp),
    /// Stash / .gitignore / patches / custom actions (`crate::wc`).
    Wc(crate::wc::WcOp),
    /// Branch / tag / upstream / merge options / worktree / Git Flow (`branchops`).
    Branch(crate::branchops::BranchOp),
}

/// An operation that stops on conflicts and can be continued or aborted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sequence {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// `git am` (Apply patch… as commits).
    Am,
}

impl Sequence {
    /// The one in progress in `repo`, if any.
    pub fn of(state: git2::RepositoryState) -> Option<Sequence> {
        use git2::RepositoryState as S;
        match state {
            S::Merge => Some(Sequence::Merge),
            S::Rebase | S::RebaseInteractive | S::RebaseMerge => Some(Sequence::Rebase),
            S::CherryPick | S::CherryPickSequence => Some(Sequence::CherryPick),
            S::Revert | S::RevertSequence => Some(Sequence::Revert),
            S::ApplyMailbox => Some(Sequence::Am),
            _ => None,
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Sequence::Merge => "merge",
            Sequence::Rebase => "rebase",
            Sequence::CherryPick => "cherry-pick",
            Sequence::Revert => "revert",
            Sequence::Am => "am",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Sequence::Merge => "merge",
            Sequence::Rebase => "rebase",
            Sequence::CherryPick => "cherry-pick",
            Sequence::Revert => "revert",
            Sequence::Am => "patch series (git am)",
        }
    }
}

impl Op {
    pub fn title(&self) -> String {
        match self {
            Op::Stage(p) => format!("Stage {} file(s)", p.len()),
            Op::StageAll => "Stage all".into(),
            Op::Unstage { paths, .. } => format!("Unstage {} file(s)", paths.len()),
            Op::UnstageAll { .. } => "Unstage all".into(),
            Op::Discard { tracked, untracked } => {
                format!("Discard {} file(s)", tracked.len() + untracked.len())
            }
            Op::RestoreFile { source, path } => {
                format!("Restore {path} from {}", &source[..7.min(source.len())])
            }
            Op::Commit { amend, .. } => if *amend { "Amend commit" } else { "Commit" }.into(),
            Op::Checkout(b) => format!("Checkout {b}"),
            Op::CheckoutRemote { local, .. } => format!("Checkout {local}"),
            Op::CheckoutCommit(c) => format!("Checkout {}", &c[..7.min(c.len())]),
            Op::CreateBranch { name, .. } => format!("Create branch {name}"),
            Op::DeleteBranch { name, .. } => format!("Delete branch {name}"),
            Op::Merge(b) => format!("Merge {b}"),
            Op::Rebase(b) => format!("Rebase onto {b}"),
            Op::Fetch => "Fetch".into(),
            Op::Pull { .. } => "Pull".into(),
            Op::Sync { .. } => "Sync".into(),
            Op::Push { .. } => "Push".into(),
            Op::PushTo {
                remote,
                local,
                remote_branch,
                ..
            } => {
                if local == remote_branch {
                    format!("Push {local} to {remote}")
                } else {
                    format!("Push {local} to {remote}/{remote_branch}")
                }
            }
            Op::CreateTag { name, .. } => format!("Create tag {name}"),
            Op::DeleteTag(t) => format!("Delete tag {t}"),
            Op::ResetTo { mode, .. } => format!("Reset ({mode})"),
            Op::Revert(c) => format!("Revert {}", &c[..7.min(c.len())]),
            Op::CherryPick(c) => format!("Cherry-pick {}", &c[..7.min(c.len())]),
            Op::RemoteAdd { name, .. } => format!("Add remote {name}"),
            Op::RemoteEdit { name, .. } => format!("Edit remote {name}"),
            Op::RemoteRemove(name) => format!("Remove remote {name}"),
            Op::AgentMerge { branch, squash, .. } => {
                format!("{} {branch}", if *squash { "Squash" } else { "Merge" })
            }
            Op::AgentFinish {
                branch,
                land,
                merge,
                ..
            } => match (land, merge) {
                (Some(l), Some(m)) if l != m => format!("Put {branch} on {l}, merge into {m}"),
                (Some(l), _) => format!("Put {branch} on {l}"),
                (None, Some(m)) => format!("Merge {branch} into {m}"),
                (None, None) => format!("Push {branch}"),
            },
            Op::AgentCleanup { branch, .. } => format!("Discard {branch}"),
            Op::AgentPush {
                branch,
                dest: Some(d),
                remote,
                ..
            } => format!("Push {branch} to {remote}/{d}"),
            Op::AgentPush { branch, .. } => format!("Push {branch}"),
            Op::AgentSync { base, .. } => format!("Update agent's copy from {base}"),
            Op::AgentRestore { .. } => "Restore agent's copy to a checkpoint".into(),
            Op::CheckoutPr { number, .. } => format!("Checkout pull request #{number}"),
            Op::Restack { top, onto, .. } => format!("Restack {top} onto {onto}"),
            Op::RebaseInteractive { base, .. } if base == "--root" => {
                "Interactive rebase from the first commit".into()
            }
            Op::RebaseInteractive { base, .. } => {
                format!("Interactive rebase onto {}", &base[..7.min(base.len())])
            }
            Op::AmendMessage(_) => "Edit commit message".into(),
            Op::BisectStart { .. } => "Bisect: start".into(),
            Op::BisectMark { term, commit } => format!(
                "Bisect: mark {} {term}",
                commit
                    .as_deref()
                    .map(|c| &c[..7.min(c.len())])
                    .unwrap_or("HEAD")
            ),
            Op::BisectReset => "Bisect: reset".into(),
            Op::BisectRun(cmd) => format!("Bisect: run {cmd}"),
            Op::Absorb(p) => format!(
                "Absorb into {} commit{}",
                p.groups.len(),
                if p.groups.len() == 1 { "" } else { "s" }
            ),
            Op::Raw(args) => format!("git {}", args.join(" ")),
            Op::RestoreBranches(list) => match list.len() {
                1 => format!("Restore branch {}", list[0].0),
                n => format!("Restore {n} branches"),
            },
            Op::DeleteBranches(names) => match names.len() {
                1 => format!("Delete branch {}", names[0]),
                n => format!("Delete {n} branches"),
            },
            Op::DeleteRemoteBranches { remote, names } => match names.len() {
                1 => format!("Delete {remote}/{}", names[0]),
                n => format!("Delete {n} branches on {remote}"),
            },
            Op::ResolveWith { paths, theirs } => format!(
                "Resolve {} file(s) using {}",
                paths.len(),
                if *theirs { "theirs" } else { "ours" }
            ),
            Op::MarkResolved(p) => format!("Mark {} file(s) resolved", p.len()),
            Op::MergeTool(p) => format!("Merge tool: {p}"),
            Op::Continue(q) => format!("Continue {}", q.noun()),
            Op::Abort(q) => format!("Abort {}", q.noun()),
            Op::SetIdentity { .. } => "Set author identity".into(),
            Op::ApplyPatch { label, .. } => label.clone(),
            Op::Submodule(o) => o.title(),
            Op::Lfs(o) => o.title(),
            Op::Sparse(o) => o.title(),
            Op::Wc(w) => w.title(),
            Op::BranchDrop(d) => d.title(),
            Op::Signing(s) => s.title(),
            Op::Branch(b) => b.title(),
        }
    }

    /// Execute: returns the commands run with their output.
    pub fn run(&self, dir: &Path) -> CmdOutput {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let with_paths = |base: &[&str], paths: &[String]| {
            let mut v = s(base);
            v.push("--".into());
            v.extend(paths.iter().cloned());
            v
        };

        let steps: Vec<(Vec<String>, Option<Vec<u8>>)> = match self {
            Op::Wc(w) => return w.run(dir),
            // a chat working right in a project's folder (no copy of its own): never remove,
            // reset or merge that folder as if it were an agent's copy
            Op::AgentCleanup { worktree, .. }
            | Op::AgentRestore { worktree, .. }
            | Op::AgentMerge { worktree, .. }
            | Op::AgentSync { worktree, .. }
                if is_main_worktree(worktree) =>
            {
                return CmdOutput {
                    ok: false,
                    text: format!(
                        "{worktree} is a project's own folder, not an agent's copy — FoxLayers \
                         doesn't remove, reset or merge it for a chat"
                    ),
                };
            }
            Op::AgentFinish {
                worktree,
                branch,
                message,
                land,
                merge,
                push,
            } => {
                return agent_finish(
                    dir,
                    worktree,
                    branch,
                    message,
                    land.as_deref(),
                    merge.as_deref(),
                    *push,
                )
            }
            Op::Stage(paths) => vec![(with_paths(&["add", "-A"], paths), None)],
            Op::StageAll => vec![(s(&["add", "-A"]), None)],
            Op::Unstage { paths, unborn } => {
                if *unborn {
                    vec![(with_paths(&["rm", "--cached", "-r", "-q"], paths), None)]
                } else {
                    vec![(with_paths(&["reset", "-q", "HEAD"], paths), None)]
                }
            }
            Op::UnstageAll { unborn } => {
                if *unborn {
                    vec![(s(&["rm", "--cached", "-r", "-q", "."]), None)]
                } else {
                    vec![(s(&["reset", "-q"]), None)]
                }
            }
            Op::Discard { tracked, untracked } => {
                let mut v = Vec::new();
                if !tracked.is_empty() {
                    v.push((with_paths(&["checkout", "-q"], tracked), None));
                }
                if !untracked.is_empty() {
                    v.push((with_paths(&["clean", "-f", "-q"], untracked), None));
                }
                v
            }
            // literal pathspec: `[`, `*` or `?` in a file name must not act as a glob
            Op::RestoreFile { source, path } => vec![(
                with_paths(
                    &[
                        "--literal-pathspecs",
                        "restore",
                        &format!("--source={source}"),
                        "--worktree",
                    ],
                    std::slice::from_ref(path),
                ),
                None,
            )],
            Op::Commit {
                message,
                amend,
                push,
                upstream,
                opts,
            } => {
                let mut c = s(&["commit", "-F", "-"]);
                if *amend {
                    c.push("--amend".into());
                }
                c.extend(opts.args());
                let mut v = vec![(c, Some(message.clone().into_bytes()))];
                if *push {
                    v.push((
                        match upstream {
                            Some((remote, branch)) => s(&["push", "-u", remote, branch]),
                            None => s(&["push"]),
                        },
                        None,
                    ));
                }
                v
            }
            Op::Checkout(b) => vec![(s(&["checkout", b]), None)],
            Op::CheckoutRemote {
                remote_branch,
                local,
            } => vec![(
                s(&["checkout", "-b", local, "--track", remote_branch]),
                None,
            )],
            Op::CheckoutCommit(c) => vec![(s(&["checkout", "--detach", c]), None)],
            Op::CreateBranch {
                name,
                start,
                checkout,
            } => {
                let mut c = if *checkout {
                    s(&["checkout", "-b", name])
                } else {
                    s(&["branch", name])
                };
                if let Some(st) = start {
                    c.push(st.clone());
                }
                vec![(c, None)]
            }
            Op::DeleteBranch { name, force } => {
                vec![(s(&["branch", if *force { "-D" } else { "-d" }, name]), None)]
            }
            Op::Merge(b) => vec![(s(&["merge", "--no-edit", b]), None)],
            Op::Rebase(b) => vec![(s(&["rebase", b]), None)],
            Op::Fetch => vec![(s(&["fetch", "--all", "--prune", "--tags"]), None)],
            Op::Pull { rebase } => vec![(
                s(&["pull", if *rebase { "--rebase" } else { "--no-rebase" }]),
                None,
            )],
            Op::Sync { pull, push } => {
                let mut v = Vec::new();
                if *pull {
                    v.push((s(&["pull", "--no-rebase"]), None));
                }
                if *push {
                    v.push((s(&["push"]), None));
                }
                v
            }
            Op::Push {
                set_upstream,
                force,
            } => {
                let mut c = s(&["push"]);
                if *force {
                    c.push("--force-with-lease".into());
                }
                if let Some((remote, branch)) = set_upstream {
                    c.push("-u".into());
                    c.push(remote.clone());
                    c.push(branch.clone());
                }
                vec![(c, None)]
            }
            Op::PushTo {
                remote,
                local,
                remote_branch,
                set_upstream,
                force,
            } => {
                let mut c = s(&["push"]);
                if *force {
                    c.push("--force-with-lease".into());
                }
                if *set_upstream {
                    c.push("-u".into());
                }
                c.push(remote.clone());
                // full ref names: also creates a remote branch with a different name
                c.push(format!("refs/heads/{local}:refs/heads/{remote_branch}"));
                vec![(c, None)]
            }
            Op::CreateTag { name, commit } => vec![(s(&["tag", name, commit]), None)],
            Op::DeleteTag(t) => vec![(s(&["tag", "-d", t]), None)],
            Op::ResetTo { commit, mode } => {
                vec![(s(&["reset", &format!("--{mode}"), commit]), None)]
            }
            Op::Revert(c) => vec![(s(&["revert", "--no-edit", c]), None)],
            Op::CherryPick(c) => vec![(s(&["cherry-pick", c]), None)],
            Op::RemoteAdd { name, url, fetch } => {
                let mut v = vec![(s(&["remote", "add", name, url]), None)];
                if *fetch {
                    v.push((s(&["fetch", name]), None));
                }
                v
            }
            Op::RemoteEdit {
                name,
                new_name,
                url,
            } => {
                let mut v = Vec::new();
                let mut current = name.clone();
                if let Some(n) = new_name.as_ref().filter(|n| *n != name) {
                    v.push((s(&["remote", "rename", name, n]), None));
                    current = n.clone();
                }
                if let Some(u) = url {
                    v.push((s(&["remote", "set-url", &current, u]), None));
                }
                v
            }
            Op::RemoteRemove(name) => vec![(s(&["remote", "remove", name]), None)],
            Op::AgentMerge {
                worktree,
                branch,
                message,
                commit_first,
                squash,
            } => {
                let mut v = Vec::new();
                if *commit_first {
                    v.push((s(&["-C", worktree, "add", "-A"]), None));
                    v.push((
                        s(&["-C", worktree, "commit", "-F", "-"]),
                        Some(message.clone().into_bytes()),
                    ));
                }
                if *squash {
                    v.push((s(&["merge", "--squash", branch]), None));
                } else {
                    v.push((
                        s(&["merge", "--no-ff", "-m", &format!("Merge {branch}"), branch]),
                        None,
                    ));
                }
                v
            }
            Op::AgentPush {
                worktree,
                branch,
                remote,
                message,
                commit_first,
                dest,
            } => {
                let mut v = Vec::new();
                if *commit_first {
                    v.push((s(&["-C", worktree, "add", "-A"]), None));
                    v.push((
                        s(&["-C", worktree, "commit", "-F", "-"]),
                        Some(message.clone().into_bytes()),
                    ));
                }
                match dest {
                    Some(d) => v.push((
                        s(&[
                            "push",
                            remote,
                            &format!("refs/heads/{branch}:refs/heads/{d}"),
                        ]),
                        None,
                    )),
                    None => v.push((s(&["push", "-u", remote, branch]), None)),
                }
                v
            }
            Op::AgentSync { worktree, base } => {
                vec![(s(&["-C", worktree, "merge", "--no-edit", base]), None)]
            }
            Op::AgentRestore {
                worktree,
                head,
                snapshot,
            } => vec![
                // back to the commit it was on, without later files …
                (s(&["-C", worktree, "reset", "-q", "--hard", head]), None),
                (s(&["-C", worktree, "clean", "-fdq"]), None),
                // … then the uncommitted state of the checkpoint, left uncommitted
                (
                    s(&["-C", worktree, "read-tree", "-u", "--reset", snapshot]),
                    None,
                ),
                (s(&["-C", worktree, "reset", "-q"]), None),
            ],
            Op::AgentCleanup {
                worktree,
                branch,
                delete_branch,
            } => {
                let mut v = vec![(s(&["worktree", "remove", "--force", worktree]), None)];
                if *delete_branch {
                    v.push((s(&["branch", "-D", branch]), None));
                }
                v
            }
            Op::Raw(args) => vec![(args.clone(), None)],
            Op::RebaseInteractive {
                base,
                todo,
                messages,
            } => {
                // the files stay: a rebase stopped on a conflict still needs them on Continue
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let tmp = std::env::temp_dir()
                    .join(format!("foxgit-rebase-{}-{nanos}", std::process::id()));
                let quote =
                    |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
                let mut text = todo.clone();
                let written = std::fs::create_dir_all(&tmp).and_then(|_| {
                    for (i, m) in messages.iter().enumerate() {
                        let f = tmp.join(format!("msg{i}.txt"));
                        std::fs::write(&f, format!("{}\n", m.trim_end()))?;
                        text = text.replace(&format!("{{MSG{i}}}"), &quote(&f));
                    }
                    std::fs::write(tmp.join("todo"), &text)
                });
                if let Err(e) = written {
                    return CmdOutput {
                        ok: false,
                        text: format!("Could not write the rebase plan: {e}"),
                    };
                }
                vec![(
                    vec![
                        "-c".into(),
                        format!("sequence.editor=cp {}", quote(&tmp.join("todo"))),
                        "rebase".into(),
                        "-i".into(),
                        "--autostash".into(),
                        base.clone(),
                    ],
                    None,
                )]
            }
            Op::Absorb(plan) => return crate::absorb::run(dir, plan),
            Op::BisectStart { bad, good } => match bad {
                Some(b) => {
                    let mut c = s(&["bisect", "start", b]);
                    c.extend(good.iter().cloned());
                    vec![(c, None)]
                }
                None => std::iter::once((s(&["bisect", "start"]), None))
                    .chain(good.iter().map(|g| (s(&["bisect", "good", g]), None)))
                    .collect(),
            },
            Op::BisectMark { term, commit } => {
                let mut c = s(&["bisect", term]);
                c.extend(commit.iter().cloned());
                vec![(c, None)]
            }
            Op::BisectReset => vec![(s(&["bisect", "reset"]), None)],
            Op::BisectRun(cmd) => vec![(s(&["bisect", "run", "sh", "-c", cmd]), None)],
            Op::AmendMessage(message) => vec![(
                s(&[
                    "commit",
                    "--amend",
                    "--only",
                    "--allow-empty",
                    "-q",
                    "-F",
                    "-",
                ]),
                Some(message.clone().into_bytes()),
            )],
            Op::RestoreBranches(list) => list
                .iter()
                .map(|(name, sha)| (s(&["branch", name, sha]), None))
                .collect(),
            Op::DeleteBranches(names) => {
                let mut c = s(&["branch", "-D"]);
                c.extend(names.iter().cloned());
                vec![(c, None)]
            }
            Op::DeleteRemoteBranches { remote, names } => {
                let mut c = s(&["push", remote, "--delete"]);
                c.extend(names.iter().cloned());
                vec![(c, None)]
            }
            Op::Restack {
                remote,
                top,
                onto,
                upstream,
                fetch_pr,
                create,
                push,
            } => {
                let mut v = Vec::new();
                if let Some(n) = fetch_pr {
                    v.push((s(&["fetch", remote, &format!("pull/{n}/head")]), None));
                }
                for b in create {
                    v.push((s(&["branch", "--track", b, &format!("{remote}/{b}")]), None));
                }
                v.push((
                    s(&[
                        "rebase",
                        "--autostash",
                        "--update-refs",
                        "--onto",
                        onto,
                        upstream,
                        top,
                    ]),
                    None,
                ));
                if !push.is_empty() {
                    let mut c = s(&["push", "--force-with-lease", remote]);
                    c.extend(
                        push.iter()
                            .map(|b| format!("refs/heads/{b}:refs/heads/{b}")),
                    );
                    v.push((c, None));
                }
                v
            }
            Op::CheckoutPr {
                remote,
                number,
                exists,
            } => {
                let local = format!("pr/{number}");
                let tracking = format!("{remote}/pr/{number}");
                let mut v = vec![(
                    s(&[
                        "fetch",
                        remote,
                        &format!("+pull/{number}/head:refs/remotes/{tracking}"),
                    ]),
                    None,
                )];
                if *exists {
                    v.push((s(&["checkout", &local]), None));
                    v.push((s(&["merge", "--ff-only", &tracking]), None));
                } else {
                    v.push((
                        s(&["checkout", "--no-track", "-b", &local, &tracking]),
                        None,
                    ));
                }
                v
            }
            Op::ResolveWith { paths, theirs } => vec![
                (
                    with_paths(
                        &["checkout", if *theirs { "--theirs" } else { "--ours" }],
                        paths,
                    ),
                    None,
                ),
                (with_paths(&["add"], paths), None),
            ],
            Op::MarkResolved(paths) => vec![(with_paths(&["add"], paths), None)],
            Op::MergeTool(path) => vec![(
                with_paths(
                    &[
                        "-c",
                        "mergetool.keepBackup=false",
                        "mergetool",
                        "--no-prompt",
                    ],
                    std::slice::from_ref(path),
                ),
                None,
            )],
            Op::Continue(q) => vec![(
                s(&["-c", "core.editor=true", q.command(), "--continue"]),
                None,
            )],
            Op::Abort(q) => vec![(s(&[q.command(), "--abort"]), None)],
            Op::SetIdentity { name, email } => {
                let mut v = Vec::new();
                if !name.trim().is_empty() {
                    v.push((s(&["config", "user.name", name.trim()]), None));
                }
                if !email.trim().is_empty() {
                    v.push((s(&["config", "user.email", email.trim()]), None));
                }
                v
            }
            Op::ApplyPatch {
                patch,
                cached,
                reverse,
                zero_context,
                ..
            } => {
                let mut c = s(&["apply", "--recount", "--whitespace=nowarn"]);
                if *cached {
                    c.push("--cached".into());
                }
                if *reverse {
                    c.push("--reverse".into());
                }
                if *zero_context {
                    c.push("--unidiff-zero".into());
                }
                c.push("-".into());
                vec![(c, Some(patch.clone()))]
            }
            Op::Submodule(o) => return o.run(dir),
            Op::Lfs(o) => return o.run(dir),
            Op::Sparse(o) => return o.run(dir),
            Op::BranchDrop(d) => d.steps(),
            Op::Signing(s) => match s.steps() {
                Ok(v) => v,
                Err(text) => return CmdOutput { ok: false, text },
            },
            Op::Branch(b) => b.steps(),
        };

        let mut log = String::new();
        for (args, input) in steps {
            log.push_str(&format!("$ git {}\n", args.join(" ")));
            let out = run_git(dir, &args, input.as_deref());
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
}

pub fn init_repo(path: &Path) -> Result<()> {
    Repository::init(path).map(|_| ()).map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Sync = pull (merge) then push: a branch 1 ahead / 1 behind ends even with its remote.
    #[test]
    fn sync_pulls_then_pushes() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let bare = root.join("remote.git");
        let run = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        for who in ["a", "b"] {
            run(root, &["clone", "-q", bare.to_str().unwrap(), who]);
            let d = root.join(who);
            run(&d, &["config", "user.email", "t@t"]);
            run(&d, &["config", "user.name", "t"]);
            run(&d, &["config", "commit.gpgsign", "false"]);
        }
        let (a, b) = (root.join("a"), root.join("b"));
        fs::write(a.join("one"), "1").unwrap();
        run(&a, &["add", "."]);
        run(&a, &["commit", "-qm", "one"]);
        run(&a, &["push", "-q", "-u", "origin", "main"]);
        run(&b, &["pull", "-q"]);
        // b moves on and pushes; a commits too: a is 1 ahead, 1 behind
        fs::write(b.join("theirs"), "t").unwrap();
        run(&b, &["add", "."]);
        run(&b, &["commit", "-qm", "theirs"]);
        run(&b, &["push", "-q"]);
        fs::write(a.join("mine"), "m").unwrap();
        run(&a, &["add", "."]);
        run(&a, &["commit", "-qm", "mine"]);
        run(&a, &["fetch", "-q"]);
        let out = Op::Sync {
            pull: true,
            push: true,
        }
        .run(&a);
        assert!(out.ok, "{}", out.text);
        run(&a, &["fetch", "-q"]);
        let st = std::process::Command::new("git")
            .args(["status", "-sb"])
            .current_dir(&a)
            .output()
            .unwrap();
        let line = String::from_utf8_lossy(&st.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        assert!(
            !line.contains("ahead") && !line.contains("behind"),
            "{line}"
        );
        assert!(a.join("theirs").exists(), "their commit came in");
    }

    #[test]
    fn failure_line_says_what_went_wrong() {
        // what GitHub answers a clone the token can't read
        let clone = "$ git clone --progress -- https://me@github.com/acme/shop.git shop\n\
                     Cloning into 'shop'...\n\
                     remote: Repository not found.\n\
                     fatal: repository 'https://github.com/acme/shop.git/' not found";
        assert_eq!(
            failure_line(clone),
            "fatal: repository 'https://github.com/acme/shop.git/' not found"
        );
        let push = "To github.com:acme/shop.git\n ! [rejected]        main -> main (fetch first)\n\
                    error: failed to push some refs to 'github.com:acme/shop.git'";
        assert_eq!(
            failure_line(push),
            "error: failed to push some refs to 'github.com:acme/shop.git'"
        );
        // no fatal / error line: the first that isn't the command or progress
        let hook = "$ git commit -m x\nCloning into 'x'...\n\nlint: 2 problems\nmore";
        assert_eq!(failure_line(hook), "lint: 2 problems");
        assert_eq!(failure_line(""), "failed");
        // a real failed clone
        let t = tempfile::tempdir().unwrap();
        let args: Vec<String> = [
            "clone",
            "--progress",
            "--",
            "/nonexistent/foxlayers-repo",
            "x",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let out = run_git(t.path(), &args, None);
        assert!(!out.ok);
        assert!(
            failure_line(&out.text).starts_with("fatal:"),
            "{}",
            out.text
        );
    }

    fn git(dir: &Path, args: &[&str]) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
    }

    fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "one\ntwo\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        fs::write(d.join("b.txt"), "สวัสดี\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "add b"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(d, &["commit", "-q", "-am", "edit a"]);
        git(d, &["merge", "-q", "--no-edit", "feature"]);
        git(d, &["tag", "v1"]);
        t
    }

    #[test]
    fn history_refs_and_graph() {
        let t = setup();
        let mut repo = Repo::open(t.path()).unwrap();
        let commits = repo.commits(100).unwrap();
        assert_eq!(commits.len(), 4);
        assert_eq!(commits[0].parents.len(), 2, "newest commit is the merge");
        let refs = repo.refs().unwrap();
        assert_eq!(refs.head_name.as_deref(), Some("main"));
        assert_eq!(refs.locals.len(), 2);
        assert_eq!(refs.tags.len(), 1);
        assert!(refs.labels[&commits[0].oid]
            .iter()
            .any(|l| l.kind == RefKind::Head));
        let input: Vec<_> = commits.iter().map(|c| (c.oid, c.parents.clone())).collect();
        let rows = crate::graph::layout(&input);
        assert_eq!(rows.iter().map(|r| r.width).max(), Some(2));
    }

    #[test]
    fn stage_commit_and_diff() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        fs::write(d.join("new.txt"), "hello\n").unwrap();
        let repo = Repo::open(d).unwrap();
        let st = repo.status().unwrap();
        assert_eq!(st.unstaged.len(), 2);
        assert!(st.staged.is_empty());

        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "a.txt".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!((diff.added, diff.removed), (1, 1));
        let untracked = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "new.txt".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(untracked.added, 1);

        assert!(Op::Stage(vec!["a.txt".into()]).run(d).ok);
        let st = repo.status().unwrap();
        assert_eq!(st.staged.len(), 1);
        let staged = repo
            .diff(
                &DiffTarget::Staged {
                    path: "a.txt".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(staged.added, 1);

        let out = Op::Commit {
            message: "change two\n".into(),
            amend: false,
            push: false,
            upstream: None,
            opts: Default::default(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        let commits = repo.commits(10).unwrap();
        assert_eq!(commits[0].summary, "change two");
        let files = repo.commit_files(commits[0].oid).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "a.txt");

        assert!(
            Op::Discard {
                tracked: vec![],
                untracked: vec!["new.txt".into()]
            }
            .run(d)
            .ok
        );
        assert!(repo.status().unwrap().is_clean());
    }

    #[test]
    fn commit_options() {
        let t = setup();
        let d = t.path();
        // a hook that always fails
        let hook = d.join(".git/hooks/pre-commit");
        fs::write(&hook, "#!/bin/sh\necho blocked by hook >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(d.join("a.txt"), "changed\n").unwrap();
        git(d, &["add", "a.txt"]);
        let commit = |opts: crate::wc::CommitOpts| {
            Op::Commit {
                message: "with options\n".into(),
                amend: false,
                push: false,
                upstream: None,
                opts,
            }
            .run(d)
        };
        if cfg!(unix) {
            let out = commit(Default::default());
            assert!(
                !out.ok && out.text.contains("blocked by hook"),
                "{}",
                out.text
            );
        }
        let out = commit(crate::wc::CommitOpts {
            no_verify: true,
            signoff: true,
            sign: false,
            author: Some("Ann Lee <ann@example.com>".into()),
        });
        assert!(out.ok, "{}", out.text);
        assert!(out
            .text
            .contains("--no-verify --signoff --author=Ann Lee <ann@example.com>"));
        let repo = Repo::open(d).unwrap();
        let c = &repo.commits(1).unwrap()[0];
        assert_eq!(
            (c.author.as_str(), c.email.as_str()),
            ("Ann Lee", "ann@example.com")
        );
        assert_eq!(c.committer, "Tester");
        assert!(
            c.message
                .contains("\n\nSigned-off-by: Tester <t@example.com>"),
            "{}",
            c.message
        );
    }

    fn apply(
        d: &Path,
        diff: &FileDiff,
        hunks: &[usize],
        sel: &dyn Fn(usize) -> bool,
        cached: bool,
        reverse: bool,
    ) {
        let patch = diff.build_patch(hunks, sel, reverse).expect("patch");
        let out = Op::ApplyPatch {
            patch: patch.clone(),
            cached,
            reverse,
            zero_context: false,
            label: "t".into(),
        }
        .run(d);
        assert!(
            out.ok,
            "{}\n---\n{}",
            out.text,
            String::from_utf8_lossy(&patch)
        );
    }

    fn git_out(d: &Path, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        run_git(d, &a, None).text
    }

    #[test]
    fn hunk_and_line_staging() {
        let t = setup();
        let d = t.path();
        let base: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        fs::write(d.join("big file ไทย.txt"), &base).unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        // two separate hunks: edit near the top and near the bottom
        let edited = base
            .replace("line 2\n", "line 2 changed\n")
            .replace("line 28\n", "line 28\nnew A\nnew B\n");
        fs::write(d.join("big file ไทย.txt"), &edited).unwrap();

        let repo = Repo::open(d).unwrap();
        let path = "big file ไทย.txt".to_string();
        let diff = repo
            .diff(&DiffTarget::Unstaged { path: path.clone() }, 3)
            .unwrap();
        assert_eq!(diff.hunks.len(), 2);

        // Stage only the 2nd hunk
        apply(d, &diff, &[1], &|_| true, true, false);
        let cached = git_out(d, &["diff", "--cached"]);
        assert!(
            cached.contains("+new A") && !cached.contains("line 2 changed"),
            "{cached}"
        );

        // Unstage just the line "new B" from the staged hunk
        let staged = repo
            .diff(&DiffTarget::Staged { path: path.clone() }, 3)
            .unwrap();
        let b = staged.lines.iter().position(|l| l.text == "new B").unwrap();
        apply(
            d,
            &staged,
            &[staged.hunk_of(b).unwrap()],
            &|i| i == b,
            true,
            true,
        );
        let cached = git_out(d, &["diff", "--cached"]);
        assert!(
            cached.contains("+new A") && !cached.contains("+new B"),
            "{cached}"
        );

        // Stage only the removed half of hunk 1 ("-line 2" without "+line 2 changed")
        let unstaged = repo
            .diff(&DiffTarget::Unstaged { path: path.clone() }, 3)
            .unwrap();
        let minus = unstaged
            .lines
            .iter()
            .position(|l| l.kind == LineKind::Removed)
            .unwrap();
        apply(
            d,
            &unstaged,
            &[unstaged.hunk_of(minus).unwrap()],
            &|i| i == minus,
            true,
            false,
        );
        let cached = git_out(d, &["diff", "--cached"]);
        assert!(
            cached.contains("-line 2") && !cached.contains("+line 2 changed"),
            "{cached}"
        );

        // Discard the "new B" line from the working tree
        let unstaged = repo
            .diff(&DiffTarget::Unstaged { path: path.clone() }, 3)
            .unwrap();
        let b = unstaged
            .lines
            .iter()
            .position(|l| l.text == "new B")
            .unwrap();
        apply(
            d,
            &unstaged,
            &[unstaged.hunk_of(b).unwrap()],
            &|i| i == b,
            false,
            true,
        );
        let content = fs::read_to_string(d.join(&path)).unwrap();
        assert!(content.contains("new A") && !content.contains("new B"));
        assert!(
            content.contains("line 2 changed"),
            "untouched change survives"
        );
    }

    #[test]
    fn crlf_and_missing_newline_survive_hunk_staging() {
        let t = setup();
        let d = t.path();
        git(d, &["config", "core.autocrlf", "false"]);
        fs::write(d.join("w.txt"), b"a\r\nb\r\nc").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "crlf"]);
        fs::write(d.join("w.txt"), b"a\r\nB\r\nc2").unwrap();
        let repo = Repo::open(d).unwrap();
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "w.txt".into(),
                },
                3,
            )
            .unwrap();
        apply(d, &diff, &[0], &|_| true, true, false);
        assert!(
            repo.status().unwrap().unstaged.is_empty(),
            "everything staged exactly"
        );
        let staged_blob = git_out(d, &["show", ":w.txt"]);
        assert_eq!(staged_blob, "a\r\nB\r\nc2");
    }

    // --- line staging of new and deleted files (partial.rs) ---

    /// Run what `partial::plan` says for the selected lines; `false` = it's a whole-file op.
    fn partial(
        d: &Path,
        diff: &FileDiff,
        sel: &dyn Fn(usize) -> bool,
        act: crate::partial::Act,
    ) -> bool {
        match crate::partial::plan(diff, &[0], sel, act).expect("a plan") {
            crate::partial::Plan::Whole => false,
            crate::partial::Plan::Apply { patch, cached } => {
                let out = Op::ApplyPatch {
                    patch: patch.clone(),
                    cached,
                    reverse: false,
                    zero_context: false,
                    label: "t".into(),
                }
                .run(d);
                assert!(
                    out.ok,
                    "{}\n---\n{}",
                    out.text,
                    String::from_utf8_lossy(&patch)
                );
                true
            }
        }
    }

    /// Exact bytes of a file in the index (None = not in the index).
    fn index_blob(repo: &Repo, path: &str) -> Option<Vec<u8>> {
        let mut index = repo.repo.index().unwrap();
        index.read(true).unwrap();
        let e = index.get_path(Path::new(path), 0)?;
        Some(repo.repo.find_blob(e.id).unwrap().content().to_vec())
    }

    fn line_of(diff: &FileDiff, raw: &[u8]) -> usize {
        diff.lines
            .iter()
            .position(|l| l.raw == raw && matches!(l.kind, LineKind::Added | LineKind::Removed))
            .unwrap_or_else(|| panic!("no line {:?}", String::from_utf8_lossy(raw)))
    }

    fn kinds(list: &[FileChange], path: &str) -> Vec<ChangeKind> {
        list.iter()
            .filter(|f| f.path == path)
            .map(|f| f.kind)
            .collect()
    }

    #[test]
    fn stage_and_unstage_lines_of_a_new_file() {
        use crate::partial::Act;
        let t = setup();
        let d = t.path();
        git(d, &["config", "core.autocrlf", "false"]);
        let path = "new dir/ใหม่ file.txt";
        let content: &[u8] = b"l1\r\nl2\r\nl3\r\nl4";
        fs::create_dir_all(d.join("new dir")).unwrap();
        fs::write(d.join(path), content).unwrap();
        let repo = Repo::open(d).unwrap();
        let unstaged = repo
            .diff(&DiffTarget::Unstaged { path: path.into() }, 3)
            .unwrap();
        assert_eq!(unstaged.delta, Some(ChangeKind::Untracked));
        // stage l1 + l4 (the last line, without a final newline)
        let (a, b) = (line_of(&unstaged, b"l1\r"), line_of(&unstaged, b"l4"));
        assert!(partial(d, &unstaged, &|i| i == a || i == b, Act::Stage));
        assert_eq!(index_blob(&repo, path).unwrap(), b"l1\r\nl4");
        let st = repo.status().unwrap();
        assert_eq!(kinds(&st.staged, path), [ChangeKind::Added]);
        assert_eq!(kinds(&st.unstaged, path), [ChangeKind::Modified]);
        assert_eq!(
            fs::read(d.join(path)).unwrap(),
            content,
            "working copy untouched"
        );

        // unstage l4 from the newly added file
        let staged = repo
            .diff(&DiffTarget::Staged { path: path.into() }, 3)
            .unwrap();
        assert_eq!(staged.delta, Some(ChangeKind::Added));
        let l4 = line_of(&staged, b"l4");
        assert!(partial(d, &staged, &|i| i == l4, Act::Unstage));
        assert_eq!(index_blob(&repo, path).unwrap(), b"l1\r\n");
        // the rest (every line) = unstage the whole file
        let staged = repo
            .diff(&DiffTarget::Staged { path: path.into() }, 3)
            .unwrap();
        assert!(!partial(d, &staged, &|_| true, Act::Unstage));
        assert_eq!(fs::read(d.join(path)).unwrap(), content);
    }

    #[test]
    fn new_file_lines_keep_non_utf8_bytes_and_the_final_newline() {
        use crate::partial::Act;
        let t = setup();
        let d = t.path();
        // Latin-1 text: not valid UTF-8
        let content: &[u8] = b"caf\xe9\nna\xefve\nend";
        fs::write(d.join("latin1.txt"), content).unwrap();
        let repo = Repo::open(d).unwrap();
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "latin1.txt".into(),
                },
                3,
            )
            .unwrap();
        let (a, b) = (line_of(&diff, b"caf\xe9"), line_of(&diff, b"na\xefve"));
        assert!(partial(d, &diff, &|i| i == a || i == b, Act::Stage));
        assert_eq!(
            index_blob(&repo, "latin1.txt").unwrap(),
            b"caf\xe9\nna\xefve\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn staging_lines_of_a_new_script_keeps_it_executable() {
        use std::os::unix::fs::PermissionsExt;
        let t = setup();
        let d = t.path();
        let p = d.join("run.sh");
        fs::write(&p, "#!/bin/sh\necho hi\necho bye\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        let repo = Repo::open(d).unwrap();
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "run.sh".into(),
                },
                3,
            )
            .unwrap();
        let first = line_of(&diff, b"#!/bin/sh");
        assert!(partial(
            d,
            &diff,
            &|i| i == first,
            crate::partial::Act::Stage
        ));
        assert!(
            git_out(d, &["ls-files", "-s", "run.sh"]).starts_with("100755"),
            "mode kept"
        );
    }

    #[test]
    fn discard_lines_of_an_untracked_file() {
        use crate::partial::Act;
        let t = setup();
        let d = t.path();
        fs::write(d.join("u.txt"), "x1\ny2\nz3\n").unwrap();
        let repo = Repo::open(d).unwrap();
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "u.txt".into(),
                },
                3,
            )
            .unwrap();
        let y = line_of(&diff, b"y2");
        assert!(partial(d, &diff, &|i| i == y, Act::Discard));
        assert_eq!(fs::read_to_string(d.join("u.txt")).unwrap(), "x1\nz3\n");
        assert!(index_blob(&repo, "u.txt").is_none(), "still untracked");
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "u.txt".into(),
                },
                3,
            )
            .unwrap();
        assert!(
            !partial(d, &diff, &|_| true, Act::Discard),
            "all = delete the file"
        );
    }

    #[test]
    fn stage_lines_of_a_deleted_file() {
        use crate::partial::Act;
        let t = setup();
        let d = t.path();
        git(d, &["config", "core.autocrlf", "false"]);
        let path = "gone file.txt";
        fs::write(d.join(path), b"a\r\nb\r\nc").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "add gone"]);
        fs::remove_file(d.join(path)).unwrap();
        let repo = Repo::open(d).unwrap();
        let diff = repo
            .diff(&DiffTarget::Unstaged { path: path.into() }, 3)
            .unwrap();
        assert_eq!(diff.delta, Some(ChangeKind::Deleted));
        // staging the removal of "b" only: the index keeps the file minus that line
        let b = line_of(&diff, b"b\r");
        assert!(partial(d, &diff, &|i| i == b, Act::Stage));
        assert_eq!(index_blob(&repo, path).unwrap(), b"a\r\nc");
        let st = repo.status().unwrap();
        assert_eq!(kinds(&st.staged, path), [ChangeKind::Modified]);
        assert_eq!(kinds(&st.unstaged, path), [ChangeKind::Deleted]);
        // staging the last line (no final newline) too
        let diff = repo
            .diff(&DiffTarget::Unstaged { path: path.into() }, 3)
            .unwrap();
        let c = line_of(&diff, b"c");
        assert!(partial(d, &diff, &|i| i == c, Act::Stage));
        assert_eq!(index_blob(&repo, path).unwrap(), b"a\r\n");
        // everything left = stage the deletion
        let diff = repo
            .diff(&DiffTarget::Unstaged { path: path.into() }, 3)
            .unwrap();
        assert!(!partial(d, &diff, &|_| true, Act::Stage));
        assert!(Op::Stage(vec![path.into()]).run(d).ok);
        assert!(index_blob(&repo, path).is_none());
        assert_eq!(
            kinds(&repo.status().unwrap().staged, path),
            [ChangeKind::Deleted]
        );
    }

    #[test]
    fn line_staging_of_a_new_file_before_the_first_commit() {
        use crate::partial::Act;
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        fs::write(d.join("first.txt"), "a\nb\nc\n").unwrap();
        let repo = Repo::open(d).unwrap();
        assert!(repo.is_head_unborn());
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "first.txt".into(),
                },
                3,
            )
            .unwrap();
        let (a, c) = (line_of(&diff, b"a"), line_of(&diff, b"c"));
        assert!(partial(d, &diff, &|i| i == a || i == c, Act::Stage));
        assert_eq!(index_blob(&repo, "first.txt").unwrap(), b"a\nc\n");
        let staged = repo
            .diff(
                &DiffTarget::Staged {
                    path: "first.txt".into(),
                },
                3,
            )
            .unwrap();
        let c = line_of(&staged, b"c");
        assert!(partial(d, &staged, &|i| i == c, Act::Unstage));
        assert_eq!(index_blob(&repo, "first.txt").unwrap(), b"a\n");
    }

    #[test]
    fn restore_lines_of_a_deleted_file_and_unstage_lines_of_a_deletion() {
        use crate::partial::Act;
        let t = setup();
        let d = t.path();
        git(d, &["config", "core.autocrlf", "false"]);
        fs::write(d.join("w.txt"), b"one\r\ntwo\r\nthree").unwrap();
        fs::write(d.join("s.txt"), b"one\ntwo\nthree").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "two files"]);
        let repo = Repo::open(d).unwrap();

        // deleted in the working copy: discarding "three" brings back a file with just that line
        fs::remove_file(d.join("w.txt")).unwrap();
        let diff = repo
            .diff(
                &DiffTarget::Unstaged {
                    path: "w.txt".into(),
                },
                3,
            )
            .unwrap();
        let three = line_of(&diff, b"three");
        assert!(partial(d, &diff, &|i| i == three, Act::Discard));
        assert_eq!(fs::read(d.join("w.txt")).unwrap(), b"three");

        // a staged deletion: unstaging "two" puts a file with just that line in the index
        git(d, &["rm", "-q", "s.txt"]);
        let diff = repo
            .diff(
                &DiffTarget::Staged {
                    path: "s.txt".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(diff.delta, Some(ChangeKind::Deleted));
        let two = line_of(&diff, b"two");
        assert!(partial(d, &diff, &|i| i == two, Act::Unstage));
        assert_eq!(index_blob(&repo, "s.txt").unwrap(), b"two\n");
        assert!(!d.join("s.txt").exists(), "working copy untouched");
    }

    #[test]
    fn remotes_add_edit_remove_and_first_push() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        let url = bare.path().display().to_string();
        let add = Op::RemoteAdd {
            name: "origin".into(),
            url: url.clone(),
            fetch: true,
        }
        .run(d);
        assert!(add.ok, "{}", add.text);
        let mut repo = Repo::open(d).unwrap();
        let refs = repo.refs().unwrap();
        assert_eq!(refs.remote_names, ["origin"]);
        assert_eq!(refs.remote_urls["origin"], url);

        // Commit & Push on a branch without upstream sets it up
        fs::write(d.join("c.txt"), "c\n").unwrap();
        git(d, &["add", "c.txt"]);
        let out = Op::Commit {
            message: "add c\n".into(),
            amend: false,
            push: true,
            upstream: Some(("origin".into(), "main".into())),
            opts: Default::default(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        let up = git_out(d, &["rev-parse", "--abbrev-ref", "main@{upstream}"]);
        assert_eq!(up.trim(), "origin/main");

        let other = tempfile::tempdir().unwrap();
        git(other.path(), &["init", "-q", "--bare"]);
        let url2 = other.path().display().to_string();
        let edit = Op::RemoteEdit {
            name: "origin".into(),
            new_name: Some("github".into()),
            url: Some(url2.clone()),
        }
        .run(d);
        assert!(edit.ok, "{}", edit.text);
        let refs = repo.refs().unwrap();
        assert_eq!(refs.remote_names, ["github"]);
        assert_eq!(refs.remote_urls["github"], url2);

        let rm = Op::RemoteRemove("github".into()).run(d);
        assert!(rm.ok, "{}", rm.text);
        assert!(repo.refs().unwrap().remote_names.is_empty());
    }

    #[test]
    fn agent_worktree_merge_and_cleanup() {
        let t = setup();
        let d = t.path();
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task");
        let wts = wt.display().to_string();
        git(d, &["worktree", "add", "-b", "agent/task", &wts, "main"]);
        // the agent edits without committing
        fs::write(wt.join("agent.txt"), "from the agent\n").unwrap();
        let out = Op::AgentMerge {
            worktree: wts.clone(),
            branch: "agent/task".into(),
            message: "Agent work\n".into(),
            commit_first: true,
            squash: false,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            fs::read_to_string(d.join("agent.txt")).unwrap(),
            "from the agent\n"
        );
        assert!(git_out(d, &["log", "-1", "--format=%s"]).contains("Merge agent/task"));

        let out = Op::AgentCleanup {
            worktree: wts.clone(),
            branch: "agent/task".into(),
            delete_branch: true,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert!(!wt.exists());
        assert!(git_out(d, &["branch", "--list", "agent/task"])
            .trim()
            .is_empty());
    }

    /// The agent's worktree on `agent/x` from `start`, with one uncommitted file.
    fn agent_copy(d: &Path, start: &str, file: &str, text: &str) -> (tempfile::TempDir, String) {
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task").display().to_string();
        git(d, &["worktree", "add", "-q", "-b", "agent/x", &wt, start]);
        fs::write(Path::new(&wt).join(file), text).unwrap();
        (wt_dir, wt)
    }

    fn worktree_count(d: &Path) -> usize {
        git_out(d, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
    }

    #[test]
    fn agent_finish_lands_on_a_branch_then_merges_it_on() {
        let t = setup();
        let d = t.path();
        git(d, &["branch", "develop"]);
        git(d, &["branch", "release"]);
        let (_keep, wt) = agent_copy(d, "develop", "agent.txt", "from the agent\n");
        let op = Op::AgentFinish {
            worktree: wt.clone(),
            branch: "agent/x".into(),
            message: "Agent work\n".into(),
            land: Some("develop".into()),
            merge: Some("release".into()),
            push: false,
        };
        assert_eq!(op.title(), "Put agent/x on develop, merge into release");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        // develop got the agent's commit as is (a fast-forward, no merge commit) …
        assert_eq!(
            git_out(d, &["rev-parse", "develop"]),
            git_out(d, &["rev-parse", "agent/x"])
        );
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%s", "develop"]),
            "Agent work"
        );
        // … and release a merge of develop
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%s", "release"]),
            "Merge develop into release"
        );
        assert_eq!(git_out(d, &["show", "release:agent.txt"]), "from the agent");
        // neither is checked out: merged in a throw-away worktree that's gone again, and the
        // main folder didn't move
        assert_eq!(worktree_count(d), 2);
        assert!(branch_contains(d, "release", "agent/x"));
        assert!(!branch_contains(d, "main", "agent/x"));
        assert_eq!(git_out(d, &["branch", "--show-current"]), "main");
        assert!(!d.join("agent.txt").exists());
    }

    #[test]
    fn agent_finish_merges_where_the_branch_is_checked_out() {
        let t = setup();
        let d = t.path();
        let (_keep, wt) = agent_copy(d, "main", "agent.txt", "work\n");
        // main moved on meanwhile: no fast-forward, a merge commit
        fs::write(d.join("c.txt"), "mine\n").unwrap();
        git(d, &["add", "c.txt"]);
        git(d, &["commit", "-q", "-m", "mine"]);
        // the user's uncommitted edit of another file stays
        fs::write(d.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        let out = Op::AgentFinish {
            worktree: wt,
            branch: "agent/x".into(),
            message: "Agent work\n".into(),
            land: Some("main".into()),
            merge: None,
            push: false,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(fs::read_to_string(d.join("agent.txt")).unwrap(), "work\n");
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%s"]),
            "Merge agent/x into main"
        );
        assert!(fs::read_to_string(d.join("a.txt"))
            .unwrap()
            .ends_with("four\n"));
        assert_eq!(worktree_count(d), 2);
    }

    #[test]
    fn agent_finish_undoes_a_conflicting_merge() {
        let t = setup();
        let d = t.path();
        git(d, &["branch", "develop"]);
        let (_keep, wt) = agent_copy(d, "develop", "a.txt", "agent\n");
        // develop changes the same line elsewhere
        let other = tempfile::tempdir().unwrap();
        let o = other.path().join("o").display().to_string();
        git(d, &["worktree", "add", "-q", &o, "develop"]);
        fs::write(Path::new(&o).join("a.txt"), "someone else\n").unwrap();
        git(Path::new(&o), &["commit", "-q", "-am", "theirs"]);
        let before = git_out(d, &["rev-parse", "develop"]);
        let out = Op::AgentFinish {
            worktree: wt,
            branch: "agent/x".into(),
            message: "Agent work\n".into(),
            land: None,
            merge: Some("develop".into()),
            push: false,
        }
        .run(d);
        assert!(!out.ok);
        assert!(out.text.contains("the merge was undone"), "{}", out.text);
        assert_eq!(git_out(d, &["rev-parse", "develop"]), before);
        // the worktree where develop is checked out is clean again
        assert!(git_out(Path::new(&o), &["status", "--porcelain"]).is_empty());
        assert!(!Path::new(&o).join(".git").join("MERGE_HEAD").exists());
        // a branch that doesn't exist
        let out = Op::AgentFinish {
            worktree: String::new(),
            branch: "agent/x".into(),
            message: String::new(),
            land: Some("nope".into()),
            merge: None,
            push: false,
        }
        .run(d);
        assert!(
            !out.ok && out.text.contains("no branch nope"),
            "{}",
            out.text
        );
    }

    #[test]
    fn agent_finish_pushes_and_catches_up_with_the_remote() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        let url = bare.path().display().to_string();
        git(d, &["remote", "add", "origin", &url]);
        git(d, &["branch", "develop"]);
        git(d, &["push", "-q", "-u", "origin", "develop"]);
        // someone else pushes to develop; our develop is behind
        let them = tempfile::tempdir().unwrap();
        let th = them.path().join("c");
        git(them.path(), &["clone", "-q", "-b", "develop", &url, "c"]);
        git(&th, &["config", "user.name", "Them"]);
        git(&th, &["config", "user.email", "them@example.com"]);
        fs::write(th.join("theirs.txt"), "x\n").unwrap();
        git(&th, &["add", "."]);
        git(&th, &["commit", "-q", "-m", "theirs"]);
        git(&th, &["push", "-q"]);
        git(d, &["branch", "-D", "develop"]);
        // only origin/develop is left locally: the branch is made from it
        let (_keep, wt) = agent_copy(d, "origin/develop", "agent.txt", "work\n");
        let out = Op::AgentFinish {
            worktree: wt,
            branch: "agent/x".into(),
            message: "Agent work\n".into(),
            land: None,
            merge: Some("develop".into()),
            push: true,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert!(
            out.text.contains("Pushed develop to origin"),
            "{}",
            out.text
        );
        let remote_log = git_out(bare.path(), &["log", "--format=%s", "develop"]);
        assert!(
            remote_log.starts_with("Merge agent/x into develop"),
            "{remote_log}"
        );
        assert!(remote_log.contains("theirs"), "{remote_log}");
    }

    /// A chat working right in the project's folder: discarding / restoring / merging it never
    /// touches the folder or its branch.
    #[test]
    fn agent_ops_never_touch_a_projects_own_folder() {
        let t = setup();
        let d = t.path();
        let ds = d.display().to_string();
        fs::write(d.join("mine.txt"), "my work\n").unwrap();
        for op in [
            Op::AgentCleanup {
                worktree: ds.clone(),
                branch: "main".into(),
                delete_branch: true,
            },
            Op::AgentRestore {
                worktree: ds.clone(),
                head: "HEAD~1".into(),
                snapshot: "HEAD~1".into(),
            },
            Op::AgentSync {
                worktree: ds.clone(),
                base: "feature".into(),
            },
        ] {
            let out = op.run(d);
            assert!(
                !out.ok && out.text.contains("project's own folder"),
                "{}",
                out.text
            );
        }
        assert!(d.join(".git").is_dir());
        assert_eq!(fs::read_to_string(d.join("mine.txt")).unwrap(), "my work\n");
        assert_eq!(git_out(d, &["branch", "--show-current"]), "main");
        assert!(!git_out(d, &["branch", "--list", "main"]).trim().is_empty());
        // an agent's copy (a linked worktree) is still fine to remove
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task");
        let wts = wt.display().to_string();
        git(d, &["worktree", "add", "-q", "-b", "agent/x", &wts, "main"]);
        assert!(!is_main_worktree(&wts) && is_main_worktree(&ds));
        let out = Op::AgentCleanup {
            worktree: wts,
            branch: "agent/x".into(),
            delete_branch: true,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert!(!wt.exists());
    }

    #[test]
    fn agent_push_commits_then_pushes_the_branch() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        git(
            d,
            &[
                "remote",
                "add",
                "origin",
                &bare.path().display().to_string(),
            ],
        );
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task");
        let wts = wt.display().to_string();
        git(d, &["worktree", "add", "-b", "agent/push", &wts, "main"]);
        fs::write(wt.join("x.txt"), "x\n").unwrap();
        let out = Op::AgentPush {
            worktree: wts,
            branch: "agent/push".into(),
            remote: "origin".into(),
            message: "Agent work\n".into(),
            commit_first: true,
            dest: None,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        let remote = git_out(bare.path(), &["log", "-1", "--format=%s", "agent/push"]);
        assert_eq!(remote.trim(), "Agent work");
        let up = git_out(d, &["rev-parse", "--abbrev-ref", "agent/push@{upstream}"]);
        assert_eq!(up.trim(), "origin/agent/push");
    }

    /// Address review / Fix CI: the agent starts from origin/<pr branch> and pushes onto it.
    #[test]
    fn agent_push_onto_an_existing_remote_branch() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        let url = bare.path().display().to_string();
        git(d, &["remote", "add", "origin", &url]);
        git(d, &["push", "-q", "origin", "main:feature/pr"]);
        git(d, &["fetch", "-q", "origin"]);
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task");
        let wts = wt.display().to_string();
        git(
            d,
            &[
                "worktree",
                "add",
                "-b",
                "agent/fix",
                &wts,
                "origin/feature/pr",
            ],
        );
        fs::write(wt.join("fix.txt"), "fixed\n").unwrap();
        let op = Op::AgentPush {
            worktree: wts,
            branch: "agent/fix".into(),
            remote: "origin".into(),
            message: "Address review\n".into(),
            commit_first: true,
            dest: Some("feature/pr".into()),
        };
        assert_eq!(op.title(), "Push agent/fix to origin/feature/pr");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        let remote = git_out(bare.path(), &["log", "-1", "--format=%s", "feature/pr"]);
        assert_eq!(remote.trim(), "Address review");
        // no agent/fix branch on the remote, no upstream set
        assert!(git_out(bare.path(), &["branch", "--list", "agent/fix"])
            .trim()
            .is_empty());
    }

    #[test]
    fn restack_after_the_parent_was_squash_merged() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        git(
            d,
            &[
                "remote",
                "add",
                "origin",
                &bare.path().display().to_string(),
            ],
        );
        // main ← part-1 ← part-2 ← part-3
        for (b, from) in [
            ("part-1", "main"),
            ("part-2", "part-1"),
            ("part-3", "part-2"),
        ] {
            git(d, &["checkout", "-q", "-b", b, from]);
            fs::write(d.join(format!("{b}.txt")), format!("{b}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", b]);
        }
        git(
            d,
            &["push", "-q", "origin", "main", "part-1", "part-2", "part-3"],
        );
        git(d, &["fetch", "-q", "origin"]);
        let old_part1 = git_out(d, &["rev-parse", "part-1"]).trim().to_string();
        // part-1 is squash-merged on the remote's main
        git(d, &["checkout", "-q", "main"]);
        git(d, &["merge", "-q", "--squash", "part-1"]);
        git(d, &["commit", "-q", "-m", "Part 1 (#1)"]);
        git(d, &["push", "-q", "origin", "main"]);
        git(d, &["fetch", "-q", "origin"]);
        // part-2 has no local branch (created from the remote's)
        git(d, &["branch", "-D", "part-2"]);
        let op = Op::Restack {
            remote: "origin".into(),
            top: "part-3".into(),
            onto: "origin/main".into(),
            upstream: old_part1,
            fetch_pr: None,
            create: vec!["part-2".into()],
            push: vec!["part-2".into(), "part-3".into()],
        };
        assert_eq!(op.title(), "Restack part-3 onto origin/main");
        let out = op.run(d);
        if out.text.contains("update-refs") && !out.ok {
            return; // git < 2.38
        }
        assert!(out.ok, "{}", out.text);
        let log = |r: &str| git_out(bare.path(), &["log", "--format=%s", r]);
        assert_eq!(
            log("part-3").lines().take(4).collect::<Vec<_>>(),
            ["part-3", "part-2", "Part 1 (#1)", "Merge branch 'feature'"]
        );
        assert_eq!(
            log("part-2").lines().take(2).collect::<Vec<_>>(),
            ["part-2", "Part 1 (#1)"]
        );
        assert_eq!(git_out(d, &["branch", "--show-current"]).trim(), "part-3");
    }

    #[test]
    fn interactive_rebase_reorders_squashes_rewords_and_drops() {
        let t = setup();
        let d = t.path();
        let base = git_out(d, &["rev-parse", "HEAD"]).trim().to_string();
        for n in ["one", "two", "three", "four"] {
            fs::write(d.join(format!("{n}.txt")), format!("{n}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", n]);
        }
        let repo = git2::Repository::open(d).unwrap();
        let mut rows = crate::rebase::rows(&repo, git2::Oid::from_str(&base).unwrap()).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.message.as_str()).collect::<Vec<_>>(),
            ["one", "two", "three", "four"]
        );
        // four first, three fixed up into it with a new message, two dropped, one kept
        rows.swap(0, 3); // four two three one
        rows.swap(1, 2); // four three two one
        rows[0].new_message = Some("Four and three".into());
        rows[1].act = crate::rebase::Act::Fixup;
        rows[2].act = crate::rebase::Act::Drop;
        let (todo, messages) = crate::rebase::todo(&rows).unwrap();
        let out = Op::RebaseInteractive {
            base: base.clone(),
            todo,
            messages,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        let log = git_out(d, &["log", "--format=%s", &format!("{base}..HEAD")]);
        assert_eq!(log.lines().collect::<Vec<_>>(), ["one", "Four and three"]);
        assert!(!d.join("two.txt").exists());
        assert!(d.join("three.txt").exists() && d.join("four.txt").exists());
    }

    /// Plan a quick history edit on the repository as it is now and run it.
    fn quick_edit(d: &Path, edit: impl Fn(&crate::rewrite::Line) -> crate::rewrite::Edit) {
        let repo = git2::Repository::open(d).unwrap();
        let line = crate::rewrite::line(&repo, 300).unwrap();
        let p = crate::rewrite::plan(&line, &edit(&line)).unwrap();
        let out = p.op.run(d);
        assert!(out.ok, "{}", out.text);
    }

    fn by_subject(line: &crate::rewrite::Line, s: &str) -> git2::Oid {
        line.rows
            .iter()
            .find(|r| r.message.lines().next() == Some(s))
            .unwrap_or_else(|| panic!("no commit {s}"))
            .oid
    }

    fn subjects(d: &Path, n: usize) -> Vec<String> {
        git_out(d, &["log", "--format=%s", &format!("-{n}")])
            .lines()
            .map(String::from)
            .collect()
    }

    #[test]
    fn quick_edits_reword_squash_fixup_drop_move() {
        use crate::rewrite::Edit;
        let t = setup();
        let d = t.path();
        for n in ["one", "two", "three", "four"] {
            fs::write(d.join(format!("{n}.txt")), format!("{n}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", n]);
        }
        let repo = git2::Repository::open(d).unwrap();
        let line = crate::rewrite::line(&repo, 300).unwrap();
        // the line stops at the merge below "one"
        assert_eq!(line.rows.len(), 4);
        assert!(line.merge.is_some() && line.below == line.merge);
        assert_eq!(line.pushed_from, None);

        // reword an older commit, with uncommitted work around (autostash)
        fs::write(d.join("a.txt"), "one\ntwo\nthree\nwip\n").unwrap();
        let before = git_out(d, &["rev-parse", "HEAD"]).trim().to_string();
        quick_edit(d, |l| {
            Edit::Reword(
                by_subject(l, "two"),
                "Two, reworded\n\n#123 a line that starts with a hash".into(),
            )
        });
        assert_eq!(
            subjects(d, 5),
            [
                "four",
                "three",
                "Two, reworded",
                "one",
                "Merge branch 'feature'"
            ]
        );
        assert!(git_out(d, &["log", "-1", "--format=%B", "HEAD~2"]).contains("#123 a line"));
        assert_eq!(
            fs::read_to_string(d.join("a.txt")).unwrap(),
            "one\ntwo\nthree\nwip\n"
        );
        // Undo reads the rebase (with the amend inside it) and goes back to before it
        let repo = git2::Repository::open(d).unwrap();
        let head = repo.head().unwrap().target().unwrap();
        let undo = crate::undo::plan(&crate::undo::entries(&repo, 50), head, |_| false).unwrap();
        assert_eq!(undo.label, "Undo rebase");
        assert_eq!(
            undo.op,
            Op::ResetTo {
                commit: before,
                mode: "keep".into()
            }
        );
        git(d, &["checkout", "-q", "--", "a.txt"]);

        // reword HEAD: amend the message only, staged changes stay staged
        fs::write(d.join("staged.txt"), "s\n").unwrap();
        git(d, &["add", "staged.txt"]);
        quick_edit(d, |l| Edit::Reword(by_subject(l, "four"), "Four!".into()));
        assert_eq!(subjects(d, 1), ["Four!"]);
        assert_eq!(
            git_out(d, &["diff", "--cached", "--name-only"]).trim(),
            "staged.txt"
        );
        assert!(git_out(d, &["show", "--name-only", "--format=", "HEAD"])
            .lines()
            .all(|l| l != "staged.txt"));
        git(d, &["rm", "-q", "--cached", "staged.txt"]);
        fs::remove_file(d.join("staged.txt")).unwrap();

        // squash HEAD into its parent: both messages
        quick_edit(d, |l| Edit::Squash(by_subject(l, "Four!")));
        assert_eq!(subjects(d, 2), ["three", "Two, reworded"]);
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%B"]).trim(),
            "three\n\nFour!"
        );
        assert!(d.join("four.txt").exists());

        // fixup keeps the parent's message
        quick_edit(d, |l| Edit::Fixup(by_subject(l, "three")));
        assert_eq!(subjects(d, 2), ["Two, reworded", "one"]);
        assert!(d.join("three.txt").exists());

        for n in ["five", "six", "seven"] {
            fs::write(d.join(format!("{n}.txt")), format!("{n}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", n]);
        }
        // move up / down / drag
        quick_edit(d, |l| Edit::MoveUp(by_subject(l, "five")));
        assert_eq!(subjects(d, 3), ["seven", "five", "six"]);
        quick_edit(d, |l| Edit::MoveDown(by_subject(l, "seven")));
        assert_eq!(subjects(d, 3), ["five", "seven", "six"]);
        quick_edit(d, |l| Edit::Move(by_subject(l, "five"), 3));
        assert_eq!(subjects(d, 4), ["seven", "six", "Two, reworded", "five"]);

        // drop an older commit, then HEAD
        quick_edit(d, |l| Edit::Drop(by_subject(l, "Two, reworded")));
        assert!(!d.join("two.txt").exists());
        assert_eq!(subjects(d, 3), ["seven", "six", "five"]);
        quick_edit(d, |l| Edit::Drop(by_subject(l, "seven")));
        assert_eq!(subjects(d, 2), ["six", "five"]);
        assert!(!d.join("seven.txt").exists());

        // squash selected, with a new message
        quick_edit(d, |l| {
            Edit::SquashMany(
                vec![by_subject(l, "six"), by_subject(l, "five")],
                "Five and six".into(),
            )
        });
        assert_eq!(subjects(d, 2), ["Five and six", "one"]);
        assert!(d.join("five.txt").exists() && d.join("six.txt").exists());
        assert!(git_out(d, &["status", "--porcelain"]).trim().is_empty());
    }

    #[test]
    fn quick_edits_reach_the_root_commit() {
        use crate::rewrite::Edit;
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        for n in ["root", "two", "three"] {
            fs::write(d.join(format!("{n}.txt")), format!("{n}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", n]);
        }
        let root = git_out(d, &["rev-list", "--max-parents=0", "HEAD"]);
        // dropping the second commit keeps the root as it is (`--root`, picked unchanged)
        quick_edit(d, |l| Edit::Drop(by_subject(l, "two")));
        assert_eq!(subjects(d, 5), ["three", "root"]);
        assert_eq!(git_out(d, &["rev-list", "--max-parents=0", "HEAD"]), root);
        // reword the root, then melt the other commit into it
        quick_edit(d, |l| Edit::Reword(by_subject(l, "root"), "Start".into()));
        assert_eq!(subjects(d, 5), ["three", "Start"]);
        quick_edit(d, |l| Edit::Fixup(by_subject(l, "three")));
        assert_eq!(subjects(d, 5), ["Start"]);
        assert!(d.join("three.txt").exists());
        let repo = git2::Repository::open(d).unwrap();
        let line = crate::rewrite::line(&repo, 300).unwrap();
        assert!(crate::rewrite::plan(&line, &Edit::Drop(line.rows[0].oid)).is_err());
    }

    /// main = "base" (app.txt: line 1 … line 12) pushed to a bare `origin`; branch `feature`
    /// (no upstream) with commits made by `commits`.
    fn absorb_repo(commits: &[(&str, &[(usize, &str)])]) -> (tempfile::TempDir, tempfile::TempDir) {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        let base: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        fs::write(d.join("app.txt"), base).unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        let url = bare.path().display().to_string();
        git(d, &["remote", "add", "origin", &url]);
        git(d, &["push", "-q", "origin", "main"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        for (msg, edits) in commits {
            set_lines(d, edits);
            git(d, &["commit", "-q", "-am", msg]);
        }
        (t, bare)
    }

    /// Replace lines of app.txt (1-based); "" deletes, "a\nb" adds lines.
    fn set_lines(d: &Path, edits: &[(usize, &str)]) {
        let text = fs::read_to_string(d.join("app.txt")).unwrap();
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        for (n, s) in edits {
            lines[n - 1] = s.to_string();
        }
        let out: String = lines
            .iter()
            .filter(|l| !l.is_empty())
            .map(|l| format!("{l}\n"))
            .collect();
        fs::write(d.join("app.txt"), out).unwrap();
    }

    #[test]
    fn absorb_puts_staged_hunks_into_their_commits() {
        let (t, _bare) = absorb_repo(&[
            ("c1", &[(2, "TWO"), (3, "THREE"), (4, "FOUR")]),
            ("c2", &[(9, "NINE")]),
        ]);
        let d = t.path();
        fs::write(d.join("b.txt"), "b\n").unwrap();
        git(d, &["add", "b.txt"]);
        git(d, &["commit", "-q", "-m", "c3 adds b"]);
        let head = git_out(d, &["rev-parse", "HEAD"]).trim().to_string();
        // staged: line 2 (c1), an insertion inside c1's lines, line 5 (base), line 9 (c2),
        // a new file; unstaged: b.txt
        set_lines(
            d,
            &[(2, "TWO!"), (3, "THREE\n3.5"), (5, "FIVE"), (9, "NINE!")],
        );
        fs::write(d.join("new file.txt"), "new\n").unwrap();
        git(d, &["add", "app.txt", "new file.txt"]);
        fs::write(d.join("b.txt"), "b changed\n").unwrap();
        let worktree = fs::read_to_string(d.join("app.txt")).unwrap();

        let a = crate::absorb::analyze(d).unwrap();
        assert_eq!(a.since, "since origin/main");
        assert_eq!(a.cands.len(), 3);
        let subject = |h: &crate::absorb::Hunk| match &h.target {
            Ok(o) => a
                .cands
                .iter()
                .find(|c| c.oid == *o)
                .unwrap()
                .subject
                .clone(),
            Err(e) => format!("stays: {e}"),
        };
        let got: Vec<(String, u32, String)> = a
            .hunks
            .iter()
            .map(|h| (h.path.clone(), h.old_start, subject(h)))
            .collect();
        assert_eq!(
            got,
            [
                ("app.txt".to_string(), 2, "c1".to_string()),
                ("app.txt".into(), 3, "c1".into()),
                (
                    "app.txt".into(),
                    5,
                    "stays: Last changed before your own commits".into()
                ),
                ("app.txt".into(), 9, "c2".into()),
                (
                    "new file.txt".into(),
                    0,
                    "stays: New file — nothing to absorb into".into()
                ),
            ]
        );
        let plan = a.plan().unwrap();
        assert_eq!(plan.groups.len(), 2);
        let op = Op::Absorb(Box::new(plan));
        assert_eq!(op.title(), "Absorb into 2 commits");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);

        assert_eq!(subjects(d, 4), ["c3 adds b", "c2", "c1", "base"]);
        let c1 = git_out(d, &["show", "HEAD~2:app.txt"]);
        assert_eq!(
            c1.lines().take(6).collect::<Vec<_>>(),
            ["line 1", "TWO!", "THREE", "3.5", "FOUR", "line 5"]
        );
        let now = git_out(d, &["show", "HEAD:app.txt"]);
        assert!(now.contains("NINE!\n") && !now.contains("FIVE"));
        // what wasn't absorbed is still staged, the unstaged change still unstaged
        assert_eq!(
            git_out(d, &["diff", "--cached", "--name-only"]),
            "app.txt\nnew file.txt"
        );
        let staged = git_out(d, &["diff", "--cached", "-U0", "app.txt"]);
        assert!(
            staged.contains("+FIVE") && !staged.contains("TWO"),
            "{staged}"
        );
        assert_eq!(git_out(d, &["diff", "--name-only"]).trim(), "b.txt");
        assert_eq!(fs::read_to_string(d.join("app.txt")).unwrap(), worktree);
        assert!(!git_out(d, &["log", "--format=%s"]).contains("fixup!"));

        // Undo: back to before the absorb, everything staged again
        let repo = git2::Repository::open(d).unwrap();
        let now = repo.head().unwrap().target().unwrap();
        let undo = crate::undo::plan(&crate::undo::entries(&repo, 50), now, |_| false).unwrap();
        assert_eq!(undo.label, "Undo absorb");
        assert_eq!(
            undo.op,
            Op::ResetTo {
                commit: head.clone(),
                mode: "soft".into()
            }
        );
        let out = undo.op.run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["rev-parse", "HEAD"]).trim(), head);
        let staged = git_out(d, &["diff", "--cached", "-U0", "app.txt"]);
        assert!(
            staged.contains("+TWO!") && staged.contains("+NINE!"),
            "{staged}"
        );
    }

    #[test]
    fn absorb_puts_everything_back_when_the_rebase_conflicts() {
        // the fix belongs to c1, but c2 changed the very next line
        let (t, _bare) = absorb_repo(&[("c1", &[(2, "TWO")]), ("c2", &[(3, "THREE")])]);
        let d = t.path();
        let head = git_out(d, &["rev-parse", "HEAD"]).trim().to_string();
        set_lines(d, &[(2, "TWO!")]);
        git(d, &["add", "app.txt"]);
        let a = crate::absorb::analyze(d).unwrap();
        assert!(a.hunks[0].target.is_ok());
        let out = Op::Absorb(Box::new(a.plan().unwrap())).run(d);
        assert!(!out.ok, "{}", out.text);
        assert!(out.text.contains("nothing changed"), "{}", out.text);
        assert_eq!(git_out(d, &["rev-parse", "HEAD"]).trim(), head);
        assert_eq!(
            Sequence::of(git2::Repository::open(d).unwrap().state()),
            None
        );
        let staged = git_out(d, &["diff", "--cached", "-U0"]);
        assert!(staged.contains("+TWO!"), "{staged}");
        assert!(git_out(d, &["diff"]).trim().is_empty());
        // a stale plan is refused
        let a = crate::absorb::analyze(d).unwrap();
        fs::write(d.join("app.txt"), "changed again\n").unwrap();
        git(d, &["add", "app.txt"]);
        let out = Op::Absorb(Box::new(a.plan().unwrap())).run(d);
        assert!(
            !out.ok && out.text.contains("open Absorb again"),
            "{}",
            out.text
        );
    }

    /// c1 … c9 on main; the bug arrives in c6. Returns (dir, commit ids oldest first).
    fn bisect_repo() -> (tempfile::TempDir, Vec<String>) {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        let mut ids = Vec::new();
        for n in 1..=9 {
            let body = if n >= 6 {
                "price = 0 # bug\n"
            } else {
                "price = 10\n"
            };
            fs::write(d.join("app.txt"), format!("{body}v{n}\n")).unwrap();
            git(d, &["add", "."]);
            git(d, &["commit", "-q", "-m", &format!("c{n}")]);
            ids.push(git_out(d, &["rev-parse", "HEAD"]).trim().to_string());
        }
        (t, ids)
    }

    fn bisect_state(d: &Path) -> crate::bisect::State {
        crate::bisect::read(&git2::Repository::open(d).unwrap())
    }

    fn run_ok(d: &Path, op: Op) {
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
    }

    #[test]
    fn bisect_by_hand_finds_the_first_bad_commit() {
        let (t, ids) = bisect_repo();
        let d = t.path();
        assert!(!bisect_state(d).active);
        // the first mark starts it; the banner then wants the other end
        run_ok(
            d,
            Op::BisectStart {
                bad: Some(ids[8].clone()),
                good: Vec::new(),
            },
        );
        let st = bisect_state(d);
        assert!(st.active && !st.testing());
        assert_eq!(st.bad.map(|o| o.to_string()), Some(ids[8].clone()));
        // the conflict banner stays away; history edits are blocked
        let repo = git2::Repository::open(d).unwrap();
        assert_eq!(Sequence::of(repo.state()), None);
        assert!(crate::rewrite::blocked(&repo).is_some());
        run_ok(
            d,
            Op::BisectMark {
                term: "good".into(),
                commit: Some(ids[0].clone()),
            },
        );
        let mut seen = 0;
        loop {
            let st = bisect_state(d);
            if let Some(first) = st.first_bad {
                assert_eq!(first.to_string(), ids[5]);
                assert_eq!(st.subject(first), "c6");
                break;
            }
            assert!(st.testing(), "{st:?}");
            assert!(st.left >= 1 && crate::bisect::steps(st.left) <= 3);
            let bug = fs::read_to_string(d.join("app.txt"))
                .unwrap()
                .contains("bug");
            // skip once, to see skips counted out
            let term = match (seen, bug) {
                (1, _) => "skip",
                (_, true) => "bad",
                _ => "good",
            };
            run_ok(
                d,
                Op::BisectMark {
                    term: term.into(),
                    commit: None,
                },
            );
            if term == "skip" {
                assert_eq!(bisect_state(d).skip.len(), 1);
            }
            seen += 1;
            assert!(seen < 10, "bisect doesn't end");
        }
        run_ok(d, Op::BisectReset);
        assert!(!bisect_state(d).active);
        assert_eq!(git_out(d, &["branch", "--show-current"]).trim(), "main");
        assert_eq!(git_out(d, &["rev-parse", "HEAD"]).trim(), ids[8]);
    }

    #[test]
    fn bisect_run_finds_the_first_bad_commit() {
        let (t, ids) = bisect_repo();
        let d = t.path();
        // good first (no bad yet), then the bad end, then a script answers
        run_ok(
            d,
            Op::BisectStart {
                bad: None,
                good: vec![ids[1].clone()],
            },
        );
        let st = bisect_state(d);
        assert!(st.active && st.bad.is_none() && st.good.len() == 1);
        run_ok(
            d,
            Op::BisectMark {
                term: "bad".into(),
                commit: None,
            },
        );
        assert!(bisect_state(d).testing());
        let op = Op::BisectRun("! grep -q bug app.txt".into());
        assert_eq!(op.title(), "Bisect: run ! grep -q bug app.txt");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        // Git versions differ in whether the word 'bad' is quoted in this output.
        assert!(out.text.contains(&ids[5]), "{}", out.text);
        let st = bisect_state(d);
        assert_eq!(st.first_bad.map(|o| o.to_string()), Some(ids[5].clone()));
        assert!(!st.testing());
        run_ok(d, Op::BisectReset);
        assert!(!bisect_state(d).active);
    }

    #[test]
    fn splits_console_lines() {
        assert_eq!(
            split_args(r#"commit -m "fix: the login page" --author='A B <a@b>'"#).unwrap(),
            ["commit", "-m", "fix: the login page", "--author=A B <a@b>"]
        );
        assert_eq!(split_args(r"log a\ b").unwrap(), ["log", "a b"]);
        assert_eq!(split_args("  status  ").unwrap(), ["status"]);
        assert_eq!(split_args(r#"commit -m """#).unwrap(), ["commit", "-m", ""]);
        assert!(split_args("log 'oops").is_err());
        let t = setup();
        let out = Op::Raw(split_args("log --format=%s -1").unwrap()).run(t.path());
        assert!(out.ok && out.text.contains("Merge branch"), "{}", out.text);
    }

    #[test]
    fn agent_sync_merges_new_base_commits() {
        let t = setup();
        let d = t.path();
        let wt_dir = tempfile::tempdir().unwrap();
        let wt = wt_dir.path().join("task");
        let wts = wt.display().to_string();
        git(
            d,
            &["worktree", "add", "-q", "-b", "agent/sync", &wts, "main"],
        );
        fs::write(wt.join("agent.txt"), "agent\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "agent work"]);
        fs::write(d.join("base.txt"), "base\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base moved on"]);
        let out = Op::AgentSync {
            worktree: wts,
            base: "main".into(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert!(wt.join("base.txt").exists() && wt.join("agent.txt").exists());
    }

    #[test]
    fn push_to_a_picked_remote_branch() {
        let t = setup();
        let d = t.path();
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        git(
            d,
            &[
                "remote",
                "add",
                "origin",
                &bare.path().display().to_string(),
            ],
        );
        // a branch that isn't checked out, to a remote branch with another name, no upstream
        let out = Op::PushTo {
            remote: "origin".into(),
            local: "feature".into(),
            remote_branch: "review/feature".into(),
            set_upstream: false,
            force: false,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            git_out(bare.path(), &["log", "-1", "--format=%s", "review/feature"]).trim(),
            "add b"
        );
        assert!(git_out(d, &["config", "--get", "branch.feature.remote"])
            .trim()
            .is_empty());
        // same name with upstream
        let out = Op::PushTo {
            remote: "origin".into(),
            local: "main".into(),
            remote_branch: "main".into(),
            set_upstream: true,
            force: false,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            git_out(d, &["rev-parse", "--abbrev-ref", "main@{upstream}"]).trim(),
            "origin/main"
        );
    }

    #[test]
    fn checkout_pr_fetches_pull_head_into_local_branch() {
        // the "GitHub" side: a repo whose refs/pull/7/head points at a contributor's commit
        let t = setup();
        let d = t.path();
        let server = setup();
        let sd = server.path();
        git(sd, &["checkout", "-q", "-b", "contrib"]);
        fs::write(sd.join("pr.txt"), "from a fork\n").unwrap();
        git(sd, &["add", "."]);
        git(sd, &["commit", "-q", "-m", "pr work"]);
        git(sd, &["update-ref", "refs/pull/7/head", "contrib"]);
        git(sd, &["checkout", "-q", "main"]);
        git(d, &["remote", "add", "origin", &sd.display().to_string()]);

        let out = Op::CheckoutPr {
            remote: "origin".into(),
            number: 7,
            exists: false,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["branch", "--show-current"]).trim(), "pr/7");
        assert_eq!(git_out(d, &["log", "-1", "--format=%s"]).trim(), "pr work");
        // no upstream: a plain Push must not create pr/7 on the remote by accident
        assert!(git_out(d, &["config", "--get", "branch.pr/7.remote"])
            .trim()
            .is_empty());

        // the author pushes more; checking out again fast-forwards the existing branch
        git(sd, &["checkout", "-q", "contrib"]);
        fs::write(sd.join("pr.txt"), "from a fork\nfixup\n").unwrap();
        git(sd, &["commit", "-q", "-am", "pr fixup"]);
        git(sd, &["update-ref", "refs/pull/7/head", "contrib"]);
        git(d, &["checkout", "-q", "main"]);
        let out = Op::CheckoutPr {
            remote: "origin".into(),
            number: 7,
            exists: true,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["branch", "--show-current"]).trim(), "pr/7");
        assert_eq!(git_out(d, &["log", "-1", "--format=%s"]).trim(), "pr fixup");
    }

    #[test]
    fn resolve_conflicts_and_continue_merge() {
        let t = setup();
        let d = t.path();
        git(d, &["checkout", "-q", "-b", "other"]);
        fs::write(d.join("a.txt"), "theirs\n").unwrap();
        git(d, &["commit", "-q", "-am", "theirs"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "ours\n").unwrap();
        git(d, &["commit", "-q", "-am", "ours"]);
        let _ = Op::Merge("other".into()).run(d); // stops with a conflict
        let repo = Repo::open(d).unwrap();
        assert_eq!(Sequence::of(repo.repo.state()), Some(Sequence::Merge));
        let status = repo.status().unwrap();
        assert!(status
            .unstaged
            .iter()
            .any(|f| f.kind == ChangeKind::Conflicted));

        let out = Op::ResolveWith {
            paths: vec!["a.txt".into()],
            theirs: true,
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "theirs\n");
        let out = Op::Continue(Sequence::Merge).run(d);
        assert!(out.ok, "{}", out.text);
        let repo = Repo::open(d).unwrap();
        assert_eq!(Sequence::of(repo.repo.state()), None);
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%p"])
                .split_whitespace()
                .count(),
            2
        );
    }

    #[test]
    fn abort_rebase_and_set_identity() {
        let t = setup();
        let d = t.path();
        git(d, &["checkout", "-q", "-b", "other", "HEAD~2"]);
        fs::write(d.join("a.txt"), "clash\n").unwrap();
        git(d, &["commit", "-q", "-am", "clash"]);
        let _ = Op::Rebase("main".into()).run(d);
        let repo = Repo::open(d).unwrap();
        assert_eq!(Sequence::of(repo.repo.state()), Some(Sequence::Rebase));
        let out = Op::Abort(Sequence::Rebase).run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["branch", "--show-current"]).trim(), "other");

        let out = Op::SetIdentity {
            name: " New Name ".into(),
            email: String::new(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["config", "user.name"]).trim(), "New Name");
        assert_eq!(
            git_out(d, &["config", "user.email"]).trim(),
            "t@example.com"
        );
    }

    #[test]
    fn unborn_repo() {
        let t = tempfile::tempdir().unwrap();
        init_repo(t.path()).unwrap();
        let mut repo = Repo::open(t.path()).unwrap();
        assert!(repo.is_head_unborn());
        assert!(repo.commits(10).unwrap().is_empty());
        let refs = repo.refs().unwrap();
        assert!(refs.head_name.is_some());
        fs::write(t.path().join("x"), "x").unwrap();
        assert!(Op::StageAll.run(t.path()).ok);
        assert_eq!(repo.status().unwrap().staged.len(), 1);
        assert!(Op::UnstageAll { unborn: true }.run(t.path()).ok);
        assert_eq!(repo.status().unwrap().unstaged.len(), 1);
    }
}

#[cfg(test)]
mod bench {
    /// `RT_BENCH=/path/to/repo cargo test --release bench_load -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_load() {
        let path = std::env::var("RT_BENCH").expect("set RT_BENCH");
        let t = std::time::Instant::now();
        let mut repo = super::Repo::open(std::path::Path::new(&path)).unwrap();
        let commits = repo.commits(100_000).unwrap();
        let t_commits = t.elapsed();
        let input: Vec<_> = commits.iter().map(|c| (c.oid, c.parents.clone())).collect();
        let rows = crate::graph::layout(&input);
        let t_graph = t.elapsed();
        let refs = repo.refs().unwrap();
        println!(
            "{} commits in {:?}, graph ({} rows, max {} lanes) at {:?}, {} branches, total {:?}",
            commits.len(),
            t_commits,
            rows.len(),
            rows.iter().map(|r| r.width).max().unwrap_or(0),
            t_graph,
            refs.locals.len() + refs.remotes.len(),
            t.elapsed()
        );
    }
}
