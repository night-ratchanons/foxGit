//! Will it conflict? A merge / cherry-pick / revert / rebase tried in memory with libgit2 before
//! it runs, for the confirmations: "✔ Merges cleanly", "↷ Fast-forward", "× Conflicts in 2
//! files: …". Nothing is written to the repository: merges and picks produce an in-memory index,
//! and the trees a rebase simulation needs go to an in-memory object database backend.

use eframe::egui;
use git2::{Commit, Index, Oid, Repository};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

/// Commits a rebase check replays at most (more → skipped, it would take too long).
pub const REBASE_LIMIT: usize = 50;

/// What to try.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// Merge `0` (a branch, tag or commit) into HEAD.
    Merge(String),
    CherryPick(String),
    Revert(String),
    /// Rebase HEAD onto `0`.
    Rebase(String),
}

/// Where a rebase would stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    /// 1-based.
    pub index: usize,
    pub total: usize,
    pub short: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing to do (merge: already contained; rebase: already on top).
    UpToDate,
    FastForward,
    /// No conflicts; `commits` = how many a rebase replays.
    Clean {
        commits: usize,
    },
    /// The result would change nothing (a cherry-pick already applied …).
    Empty,
    Conflicts {
        files: Vec<String>,
        at: Option<Stop>,
    },
    /// Not checked, with why.
    Skipped(String),
    Error(String),
}

impl Outcome {
    /// One line for a confirmation; `what` = "merge", "cherry-pick", "revert" or "rebase".
    pub fn text(&self, what: &str) -> String {
        match self {
            Outcome::UpToDate => match what {
                "rebase" => "✔ Already up to date — nothing to rebase".into(),
                _ => "✔ Already up to date — nothing to merge".into(),
            },
            Outcome::FastForward => "↷ Fast-forward — no merge commit needed".into(),
            Outcome::Clean { commits } => match what {
                "merge" => "✔ Merges cleanly".into(),
                "cherry-pick" => "✔ Applies cleanly".into(),
                "revert" => "✔ Reverts cleanly".into(),
                _ => format!(
                    "✔ Rebases cleanly ({commits} commit{})",
                    if *commits == 1 { "" } else { "s" }
                ),
            },
            Outcome::Empty => match what {
                "revert" => "✔ Nothing to undo — the changes are already gone".into(),
                _ => "✔ No changes — already applied here".into(),
            },
            Outcome::Conflicts { files, at } => {
                let list = file_list(files, 4);
                let n = files.len();
                let files_text = format!(
                    "{n} file{}{}",
                    if n == 1 { "" } else { "s" },
                    if list.is_empty() {
                        String::new()
                    } else {
                        format!(": {list}")
                    }
                );
                match at {
                    Some(s) => format!(
                        "× Stops at commit {} of {} ({} {}) — conflicts in {files_text}",
                        s.index, s.total, s.short, s.summary
                    ),
                    None => format!("× Conflicts in {files_text}"),
                }
            }
            Outcome::Skipped(why) => format!("· {why}"),
            Outcome::Error(e) => format!("· Couldn't check: {e}"),
        }
    }
}

/// "a, b, c, + 2 more"
fn file_list(files: &[String], max: usize) -> String {
    let mut s = files
        .iter()
        .take(max)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > max {
        s.push_str(&format!(", + {} more", files.len() - max));
    }
    s
}

fn e(err: git2::Error) -> String {
    err.message().to_string()
}

fn commit_of<'r>(repo: &'r Repository, rev: &str) -> Result<Commit<'r>, String> {
    repo.revparse_single(rev)
        .and_then(|o| o.peel_to_commit())
        .map_err(|_| format!("{rev} not found"))
}

fn conflicted_files(index: &Index) -> Vec<String> {
    let mut out: Vec<String> = match index.conflicts() {
        Ok(cs) => cs
            .flatten()
            .filter_map(|c| {
                let entry = c.our.or(c.their).or(c.ancestor)?;
                Some(String::from_utf8_lossy(&entry.path).to_string())
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort();
    out.dedup();
    out
}

/// `index` has the same content as `tree`.
fn same_as(repo: &Repository, tree: &git2::Tree, index: &Index) -> bool {
    repo.diff_tree_to_index(Some(tree), Some(index), None)
        .map(|d| d.deltas().len() == 0)
        .unwrap_or(false)
}

/// Try `check` against HEAD.
pub fn run(repo: &Repository, check: &Check) -> Outcome {
    let head = match repo.head().and_then(|h| h.peel_to_commit()) {
        Ok(c) => c,
        Err(_) => return Outcome::Skipped("No commit checked out".into()),
    };
    let res = match check {
        Check::Merge(rev) => commit_of(repo, rev).and_then(|c| merge(repo, &head, &c)),
        Check::CherryPick(rev) => commit_of(repo, rev).and_then(|c| pick(repo, &head, &c, false)),
        Check::Revert(rev) => commit_of(repo, rev).and_then(|c| pick(repo, &head, &c, true)),
        Check::Rebase(rev) => {
            commit_of(repo, rev).and_then(|c| rebase(repo, &head, &c, REBASE_LIMIT))
        }
    };
    res.unwrap_or_else(Outcome::Error)
}

/// Merge `theirs` into `head`.
pub fn merge(repo: &Repository, head: &Commit, theirs: &Commit) -> Result<Outcome, String> {
    let (h, t) = (head.id(), theirs.id());
    if h == t || repo.graph_descendant_of(h, t).map_err(e)? {
        return Ok(Outcome::UpToDate);
    }
    if repo.graph_descendant_of(t, h).map_err(e)? {
        return Ok(Outcome::FastForward);
    }
    let index = repo.merge_commits(head, theirs, None).map_err(e)?;
    Ok(if index.has_conflicts() {
        Outcome::Conflicts {
            files: conflicted_files(&index),
            at: None,
        }
    } else {
        Outcome::Clean { commits: 1 }
    })
}

/// Cherry-pick (or revert) `commit` onto `head`.
pub fn pick(
    repo: &Repository,
    head: &Commit,
    commit: &Commit,
    revert: bool,
) -> Result<Outcome, String> {
    if commit.parent_count() > 1 {
        return Ok(Outcome::Skipped(format!(
            "{} is a merge commit — git {} needs to know which parent to use (-m)",
            &commit.id().to_string()[..7],
            if revert { "revert" } else { "cherry-pick" }
        )));
    }
    if commit.parent_count() == 0 && revert {
        return Ok(Outcome::Skipped("That's the first commit".into()));
    }
    let index = if revert {
        repo.revert_commit(commit, head, 0, None)
    } else {
        repo.cherrypick_commit(commit, head, 0, None)
    }
    .map_err(e)?;
    if index.has_conflicts() {
        return Ok(Outcome::Conflicts {
            files: conflicted_files(&index),
            at: None,
        });
    }
    let head_tree = head.tree().map_err(e)?;
    Ok(if same_as(repo, &head_tree, &index) {
        Outcome::Empty
    } else {
        Outcome::Clean { commits: 1 }
    })
}

/// Commits `git rebase onto` would replay (onto..head, no merges), oldest first.
pub fn rebase_commits(repo: &Repository, head: Oid, onto: Oid) -> Result<Vec<Oid>, String> {
    let mut walk = repo.revwalk().map_err(e)?;
    walk.push(head).map_err(e)?;
    walk.hide(onto).map_err(e)?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
        .map_err(e)?;
    let mut out = Vec::new();
    for oid in walk {
        let oid = oid.map_err(e)?;
        if repo.find_commit(oid).map_err(e)?.parent_count() <= 1 {
            out.push(oid);
        }
    }
    Ok(out)
}

/// Replay head's own commits onto `onto`, one by one, until one conflicts. At most `limit`.
pub fn rebase(
    repo: &Repository,
    head: &Commit,
    onto: &Commit,
    limit: usize,
) -> Result<Outcome, String> {
    let (h, o) = (head.id(), onto.id());
    if h == o || repo.graph_descendant_of(h, o).map_err(e)? {
        return Ok(Outcome::UpToDate);
    }
    if repo.graph_descendant_of(o, h).map_err(e)? {
        return Ok(Outcome::FastForward);
    }
    let commits = rebase_commits(repo, h, o)?;
    if commits.len() > limit {
        return Ok(Outcome::Skipped(format!(
            "{} commits to replay — not checked ahead",
            commits.len()
        )));
    }
    // trees made along the way go to memory, never to .git/objects
    let odb = repo.odb().map_err(e)?;
    let _mem = odb.add_new_mempack_backend(1000).map_err(e)?;
    let mut tree = onto.tree().map_err(e)?;
    let total = commits.len();
    for (i, oid) in commits.iter().enumerate() {
        let c = repo.find_commit(*oid).map_err(e)?;
        let base = match c.parent(0) {
            Ok(p) => p.tree().map_err(e)?,
            Err(_) => continue,
        };
        let mut index = repo
            .merge_trees(&base, &tree, &c.tree().map_err(e)?, None)
            .map_err(e)?;
        if index.has_conflicts() {
            return Ok(Outcome::Conflicts {
                files: conflicted_files(&index),
                at: Some(Stop {
                    index: i + 1,
                    total,
                    short: oid.to_string()[..7].to_string(),
                    summary: c.summary().ok().flatten().unwrap_or("").to_string(),
                }),
            });
        }
        let t = index.write_tree_to(repo).map_err(e)?;
        tree = repo.find_tree(t).map_err(e)?;
    }
    Ok(Outcome::Clean { commits: total })
}

/// A check running on a thread.
pub struct Pending {
    rx: Option<Receiver<Outcome>>,
    pub result: Option<Outcome>,
}

impl Pending {
    pub fn start(repo: PathBuf, check: Check, ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let out = match Repository::open(&repo) {
                Ok(r) => run(&r, &check),
                Err(err) => Outcome::Error(err.message().to_string()),
            };
            let _ = tx.send(out);
            ctx.request_repaint();
        });
        Self {
            rx: Some(rx),
            result: None,
        }
    }

    /// A finished result (set once).
    pub fn ready(result: Outcome) -> Self {
        Self {
            rx: None,
            result: Some(result),
        }
    }

    pub fn poll(&mut self) -> Option<&Outcome> {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(o) => {
                    self.result = Some(o);
                    self.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Outcome::Error("stopped".into()));
                    self.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        self.result.as_ref()
    }
}

/// The pre-check line under a confirmation: spinner while it runs, then the coloured result.
pub fn line(ui: &mut egui::Ui, pending: &mut Pending, what: &str) {
    let p = crate::theme::pal(ui);
    match pending.poll() {
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(
                    egui::RichText::new("Checking for conflicts…")
                        .small()
                        .color(p.subtext),
                );
            });
        }
        Some(o) => {
            let color = match o {
                Outcome::Conflicts { .. } => p.orange,
                Outcome::Skipped(_) | Outcome::Error(_) => p.faint,
                Outcome::FastForward => p.accent_hover,
                _ => p.green,
            };
            ui.add(egui::Label::new(egui::RichText::new(o.text(what)).color(color)).wrap());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::branchops::tests::{git, git_out};
    use std::fs;
    use std::path::Path;

    fn objects(d: &Path) -> usize {
        walkdir(&d.join(".git/objects"))
    }

    fn walkdir(p: &Path) -> usize {
        fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .map(|e| {
                        if e.path().is_dir() {
                            walkdir(&e.path())
                        } else {
                            1
                        }
                    })
                    .sum()
            })
            .unwrap_or(0)
    }

    /// main: a.txt, b.txt; `clean` edits b, `clash` edits a, `ahead` = main + 1, main moved on
    /// (edits a) after the branches.
    fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(d.join("b.txt"), "bee\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        git(d, &["branch", "ahead"]);
        git(d, &["checkout", "-q", "-b", "clean"]);
        fs::write(d.join("b.txt"), "bee\nbuzz\n").unwrap();
        git(d, &["commit", "-q", "-am", "edit b"]);
        git(d, &["checkout", "-q", "-b", "clash", "main"]);
        fs::write(d.join("a.txt"), "one\nTWO (clash)\nthree\n").unwrap();
        git(d, &["commit", "-q", "-am", "clash on a"]);
        fs::write(d.join("c.txt"), "new\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "add c"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "one\nTWO (main)\nthree\n").unwrap();
        git(d, &["commit", "-q", "-am", "main edits a"]);
        git(d, &["checkout", "-q", "ahead"]);
        git(d, &["merge", "-q", "--ff-only", "main"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "ahead"]);
        git(d, &["checkout", "-q", "main"]);
        t
    }

    #[test]
    fn merge_precheck_in_memory() {
        let t = setup();
        let d = t.path();
        let repo = Repository::open(d).unwrap();
        let before = objects(d);
        let head = git_out(d, &["rev-parse", "HEAD"]);
        assert_eq!(
            run(&repo, &Check::Merge("clean".into())),
            Outcome::Clean { commits: 1 }
        );
        assert_eq!(
            run(&repo, &Check::Merge("clash".into())),
            Outcome::Conflicts {
                files: vec!["a.txt".into()],
                at: None
            }
        );
        assert_eq!(
            run(&repo, &Check::Merge("ahead".into())),
            Outcome::FastForward
        );
        // main already has its own past
        assert_eq!(
            run(&repo, &Check::Merge("main~1".into())),
            Outcome::UpToDate
        );
        assert!(matches!(
            run(&repo, &Check::Merge("nope".into())),
            Outcome::Error(_)
        ));
        // nothing written: same objects, HEAD, clean status, no MERGE_HEAD
        assert_eq!(objects(d), before);
        assert_eq!(git_out(d, &["rev-parse", "HEAD"]), head);
        assert_eq!(git_out(d, &["status", "--porcelain"]), "");
        assert!(!d.join(".git/MERGE_HEAD").exists());
        // and the real merge agrees
        let out = crate::git::Op::Merge("clash".into()).run(d);
        assert!(!out.ok);
        assert!(out.text.contains("a.txt"));
    }

    #[test]
    fn cherry_pick_and_revert_precheck() {
        let t = setup();
        let d = t.path();
        let repo = Repository::open(d).unwrap();
        assert_eq!(
            run(&repo, &Check::CherryPick("clean".into())),
            Outcome::Clean { commits: 1 }
        );
        assert_eq!(
            run(&repo, &Check::CherryPick("clash~1".into())),
            Outcome::Conflicts {
                files: vec!["a.txt".into()],
                at: None
            }
        );
        // revert of main's own last commit: clean; of an older already-undone change: empty
        assert_eq!(
            run(&repo, &Check::Revert("main".into())),
            Outcome::Clean { commits: 1 }
        );
        git(d, &["merge", "-q", "--no-edit", "clean"]);
        let repo = Repository::open(d).unwrap();
        assert!(matches!(
            run(&repo, &Check::CherryPick("HEAD".into())),
            Outcome::Skipped(_)
        ));
        assert_eq!(
            run(&repo, &Check::CherryPick("clean".into())),
            Outcome::Empty
        );
    }

    #[test]
    fn rebase_precheck_finds_the_stopping_commit() {
        let t = setup();
        let d = t.path();
        git(d, &["checkout", "-q", "clash"]);
        let repo = Repository::open(d).unwrap();
        let before = objects(d);
        match run(&repo, &Check::Rebase("main".into())) {
            Outcome::Conflicts { files, at: Some(s) } => {
                assert_eq!(files, ["a.txt"]);
                assert_eq!((s.index, s.total), (1, 2));
                assert_eq!(s.summary, "clash on a");
            }
            o => panic!("{o:?}"),
        }
        git(d, &["checkout", "-q", "clean"]);
        let repo = Repository::open(d).unwrap();
        assert_eq!(
            run(&repo, &Check::Rebase("main".into())),
            Outcome::Clean { commits: 1 }
        );
        assert_eq!(objects(d), before, "the replayed trees stayed in memory");
        assert_eq!(
            run(&repo, &Check::Rebase("clean~1".into())),
            Outcome::UpToDate
        );
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let onto = repo
            .revparse_single("main")
            .unwrap()
            .peel_to_commit()
            .unwrap();
        assert!(matches!(
            rebase(&repo, &head, &onto, 0).unwrap(),
            Outcome::Skipped(_)
        ));
    }

    #[test]
    fn texts() {
        let o = Outcome::Conflicts {
            files: (1..=6).map(|i| format!("f{i}.rs")).collect(),
            at: None,
        };
        assert_eq!(
            o.text("merge"),
            "× Conflicts in 6 files: f1.rs, f2.rs, f3.rs, f4.rs, + 2 more"
        );
        let s = Outcome::Conflicts {
            files: vec!["a".into()],
            at: Some(Stop {
                index: 2,
                total: 5,
                short: "abc1234".into(),
                summary: "fix".into(),
            }),
        };
        assert_eq!(
            s.text("rebase"),
            "× Stops at commit 2 of 5 (abc1234 fix) — conflicts in 1 file: a"
        );
        assert_eq!(
            Outcome::Clean { commits: 3 }.text("rebase"),
            "✔ Rebases cleanly (3 commits)"
        );
    }
}
