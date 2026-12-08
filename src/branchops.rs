//! Branch workflow writes (`Op::Branch`): rename a branch (also on its remote), set / unset an
//! upstream, tags (annotated / signed, push, delete on a remote), merge with options, worktrees
//! and Git Flow sequences. Every operation is a list of `git` commands run in order by
//! `Op::run`; the first one that fails stops the rest (a merge conflict stops a Git Flow finish
//! right there, and the conflict banner takes over).

/// One git command (args after `git`) with optional stdin.
pub type Steps = Vec<(Vec<String>, Option<Vec<u8>>)>;

/// How a merge is made (the Merge dialog's strategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeMode {
    /// Fast-forward when possible, else a merge commit (git's default).
    #[default]
    Default,
    /// Always a merge commit (`--no-ff`).
    NoFf,
    /// Only fast-forward, fail otherwise (`--ff-only`).
    FfOnly,
    /// Bring the changes in staged, without a commit (`--squash`).
    Squash,
}

impl MergeMode {
    pub const ALL: [MergeMode; 4] = [
        MergeMode::Default,
        MergeMode::NoFf,
        MergeMode::FfOnly,
        MergeMode::Squash,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MergeMode::Default => "Default",
            MergeMode::NoFf => "Create merge commit",
            MergeMode::FfOnly => "Fast-forward only",
            MergeMode::Squash => "Squash",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            MergeMode::Default => "Fast-forward when possible, otherwise a merge commit",
            MergeMode::NoFf => "Always record a merge commit (--no-ff)",
            MergeMode::FfOnly => {
                "Only move the branch forward; stop if it has diverged (--ff-only)"
            }
            MergeMode::Squash => {
                "Stage all the changes as one new commit for you to write (--squash)"
            }
        }
    }

    pub fn flag(self) -> Option<&'static str> {
        match self {
            MergeMode::Default => None,
            MergeMode::NoFf => Some("--no-ff"),
            MergeMode::FfOnly => Some("--ff-only"),
            MergeMode::Squash => Some("--squash"),
        }
    }

    /// A message only matters when a merge commit may be made.
    pub fn takes_message(self) -> bool {
        matches!(self, MergeMode::Default | MergeMode::NoFf)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TagKind {
    /// Just a name for the commit.
    #[default]
    Lightweight,
    /// A tag object with a message, tagger and date (`-a`).
    Annotated,
    /// Annotated and signed with your GPG / SSH key (`-s`).
    Signed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BranchOp {
    /// `git branch -m`; with `remote` = (remote, branch there): push the new name with upstream,
    /// then delete the old name on the remote.
    Rename {
        old: String,
        new: String,
        remote: Option<(String, String)>,
    },
    /// `git branch --set-upstream-to=<upstream> <branch>` (`upstream` like `origin/main`).
    SetUpstream {
        branch: String,
        upstream: String,
    },
    UnsetUpstream {
        branch: String,
    },
    CreateTag {
        name: String,
        commit: String,
        kind: TagKind,
        message: String,
        /// Push it to this remote afterwards.
        push_to: Option<String>,
    },
    PushTag {
        remote: String,
        name: String,
    },
    PushAllTags {
        remote: String,
    },
    DeleteRemoteTag {
        remote: String,
        name: String,
    },
    /// `git merge` with a strategy and an optional commit message.
    Merge {
        target: String,
        mode: MergeMode,
        message: Option<String>,
    },
    /// `git worktree add`: `new_branch` = create that branch at `start` (tracking it when
    /// `track`, e.g. a remote branch); else `start` is an existing local branch to check out.
    AddWorktree {
        path: String,
        start: String,
        new_branch: Option<String>,
        track: bool,
    },
    RemoveWorktree {
        path: String,
        force: bool,
    },
    LockWorktree {
        path: String,
        reason: String,
    },
    UnlockWorktree {
        path: String,
    },
    PruneWorktrees,
    /// A planned Git Flow sequence (see `gitflow`).
    Flow {
        title: String,
        steps: Vec<Vec<String>>,
    },
}

/// `a` and `a/b` can't both be refs (one would be a file, the other a folder).
pub fn path_clash(a: &str, b: &str) -> bool {
    a.strip_prefix(b).is_some_and(|r| r.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|r| r.starts_with('/'))
}

fn folder(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

impl BranchOp {
    pub fn title(&self) -> String {
        match self {
            BranchOp::Rename { old, new, remote } => match remote {
                Some((r, _)) => format!("Rename branch {old} → {new} (also on {r})"),
                None => format!("Rename branch {old} → {new}"),
            },
            BranchOp::SetUpstream { branch, upstream } => {
                format!("Set upstream of {branch} to {upstream}")
            }
            BranchOp::UnsetUpstream { branch } => format!("Unset upstream of {branch}"),
            BranchOp::CreateTag { name, push_to, .. } => match push_to {
                Some(r) => format!("Create tag {name} and push it to {r}"),
                None => format!("Create tag {name}"),
            },
            BranchOp::PushTag { remote, name } => format!("Push tag {name} to {remote}"),
            BranchOp::PushAllTags { remote } => format!("Push all tags to {remote}"),
            BranchOp::DeleteRemoteTag { remote, name } => format!("Delete tag {name} on {remote}"),
            BranchOp::Merge { target, mode, .. } => match mode {
                MergeMode::Default => format!("Merge {target}"),
                MergeMode::NoFf => format!("Merge {target} (merge commit)"),
                MergeMode::FfOnly => format!("Fast-forward to {target}"),
                MergeMode::Squash => format!("Squash {target}"),
            },
            BranchOp::AddWorktree { path, .. } => format!("New worktree {}", folder(path)),
            BranchOp::RemoveWorktree { path, .. } => format!("Remove worktree {}", folder(path)),
            BranchOp::LockWorktree { path, .. } => format!("Lock worktree {}", folder(path)),
            BranchOp::UnlockWorktree { path } => format!("Unlock worktree {}", folder(path)),
            BranchOp::PruneWorktrees => "Prune worktrees".into(),
            BranchOp::Flow { title, .. } => title.clone(),
        }
    }

    /// The git commands, in order.
    pub fn steps(&self) -> Steps {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            BranchOp::Rename { old, new, remote } => {
                let mut v = vec![(s(&["branch", "-m", old, new]), None)];
                if let Some((r, theirs)) = remote {
                    let push = (
                        s(&[
                            "push",
                            "-u",
                            r,
                            &format!("refs/heads/{new}:refs/heads/{new}"),
                        ]),
                        None,
                    );
                    let delete = (s(&["push", r, "--delete", theirs]), None);
                    if theirs == new {
                        v.push(push);
                    } else if path_clash(theirs, new) {
                        // `a` → `a/b`: the remote can't hold both, so the old name goes first
                        v.push(delete);
                        v.push(push);
                    } else {
                        // push first: if that fails, nothing was deleted
                        v.push(push);
                        v.push(delete);
                    }
                }
                v
            }
            BranchOp::SetUpstream { branch, upstream } => vec![(
                s(&["branch", &format!("--set-upstream-to={upstream}"), branch]),
                None,
            )],
            BranchOp::UnsetUpstream { branch } => {
                vec![(s(&["branch", "--unset-upstream", branch]), None)]
            }
            BranchOp::CreateTag {
                name,
                commit,
                kind,
                message,
                push_to,
            } => {
                let mut v = vec![match kind {
                    TagKind::Lightweight => (s(&["tag", name, commit]), None),
                    TagKind::Annotated | TagKind::Signed => (
                        s(&[
                            "tag",
                            if *kind == TagKind::Signed { "-s" } else { "-a" },
                            "-F",
                            "-",
                            name,
                            commit,
                        ]),
                        Some(format!("{}\n", message.trim_end()).into_bytes()),
                    ),
                }];
                if let Some(r) = push_to {
                    v.push((s(&["push", r, &format!("refs/tags/{name}")]), None));
                }
                v
            }
            BranchOp::PushTag { remote, name } => {
                vec![(s(&["push", remote, &format!("refs/tags/{name}")]), None)]
            }
            BranchOp::PushAllTags { remote } => vec![(s(&["push", remote, "--tags"]), None)],
            BranchOp::DeleteRemoteTag { remote, name } => vec![(
                s(&["push", remote, "--delete", &format!("refs/tags/{name}")]),
                None,
            )],
            BranchOp::Merge {
                target,
                mode,
                message,
            } => {
                let mut c = s(&["merge"]);
                if let Some(f) = mode.flag() {
                    c.push(f.into());
                }
                if mode.takes_message() {
                    match message.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
                        Some(m) => {
                            c.push("-m".into());
                            c.push(m.to_string());
                        }
                        None => c.push("--no-edit".into()),
                    }
                }
                c.push(target.clone());
                vec![(c, None)]
            }
            BranchOp::AddWorktree {
                path,
                start,
                new_branch,
                track,
            } => {
                let mut c = s(&["worktree", "add"]);
                if let Some(b) = new_branch {
                    c.push(if *track { "--track" } else { "--no-track" }.into());
                    c.push("-b".into());
                    c.push(b.clone());
                }
                c.push(path.clone());
                c.push(start.clone());
                vec![(c, None)]
            }
            BranchOp::RemoveWorktree { path, force } => {
                let mut c = s(&["worktree", "remove"]);
                if *force {
                    c.push("--force".into());
                }
                c.push(path.clone());
                vec![(c, None)]
            }
            BranchOp::LockWorktree { path, reason } => {
                let mut c = s(&["worktree", "lock"]);
                if !reason.trim().is_empty() {
                    c.push("--reason".into());
                    c.push(reason.trim().to_string());
                }
                c.push(path.clone());
                vec![(c, None)]
            }
            BranchOp::UnlockWorktree { path } => vec![(s(&["worktree", "unlock", path]), None)],
            BranchOp::PruneWorktrees => vec![(s(&["worktree", "prune", "-v"]), None)],
            BranchOp::Flow { steps, .. } => steps.iter().map(|c| (c.clone(), None)).collect(),
        }
    }

    /// The commands as a person would type them (for confirmations).
    pub fn commands(&self) -> Vec<String> {
        self.steps().iter().map(|(a, _)| command_line(a)).collect()
    }
}

/// `git <args>` with arguments quoted when needed.
pub fn command_line(args: &[String]) -> String {
    let mut out = String::from("git");
    for a in args {
        out.push(' ');
        let special = |c: char| c.is_whitespace() || "'\"$`\\|&;<>()*?!#~".contains(c);
        if a.contains('\'') && !a.contains(['"', '$', '`', '\\', '!']) {
            // "Merge branch 'x'" reads better than 'Merge branch '\''x'\'''
            out.push('"');
            out.push_str(a);
            out.push('"');
        } else if a.is_empty() || a.contains(special) {
            out.push('\'');
            out.push_str(&a.replace('\'', "'\\''"));
            out.push('\'');
        } else {
            out.push_str(a);
        }
    }
    out
}

/// Why `name` can't be a new branch / tag name (`kind` = "branch" or "tag"), if it can't.
pub fn name_problem(name: &str, kind: &str, existing: &[&str]) -> Option<String> {
    let n = name.trim();
    if n.is_empty() {
        return Some(String::new());
    }
    if n.contains(char::is_whitespace) {
        return Some(format!("A {kind} name can't contain spaces"));
    }
    let full = if kind == "tag" {
        format!("refs/tags/{n}")
    } else {
        format!("refs/heads/{n}")
    };
    if !git2::Reference::is_valid_name(&full) || n.starts_with('-') || n == "HEAD" {
        return Some(format!("“{n}” isn't a valid {kind} name"));
    }
    if existing.contains(&n) {
        return Some(format!("A {kind} named “{n}” already exists"));
    }
    // a branch `a/b` can't exist next to a branch `a` (they'd share a file path)
    if let Some(e) = existing.iter().find(|e| path_clash(e, n)) {
        return Some(format!("Clashes with the existing {kind} “{e}”"));
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::git::Op;
    use std::fs;
    use std::path::Path;

    pub fn git(dir: &Path, args: &[&str]) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = crate::git::run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
    }

    pub fn git_out(dir: &Path, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        crate::git::run_git(dir, &a, None).text
    }

    /// main (2 commits) + feature (1 more commit), on main; a bare `origin` with both pushed.
    pub fn setup_with_remote() -> (tempfile::TempDir, tempfile::TempDir) {
        let t = tempfile::tempdir().unwrap();
        let bare = tempfile::tempdir().unwrap();
        let d = t.path();
        git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        git(d, &["config", "tag.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "one\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        fs::write(d.join("a.txt"), "one\ntwo\n").unwrap();
        git(d, &["commit", "-q", "-am", "second"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        fs::write(d.join("f.txt"), "feature\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "feature work"]);
        git(d, &["checkout", "-q", "main"]);
        let url = format!("file://{}", bare.path().display());
        git(d, &["remote", "add", "origin", &url]);
        git(d, &["push", "-q", "-u", "origin", "main", "feature"]);
        (t, bare)
    }

    fn run(d: &Path, op: BranchOp) {
        let out = Op::Branch(op).run(d);
        assert!(out.ok, "{}", out.text);
    }

    #[test]
    fn rename_branch_locally_and_on_the_remote() {
        let (t, bare) = setup_with_remote();
        let d = t.path();
        run(
            d,
            BranchOp::Rename {
                old: "feature".into(),
                new: "feature/login".into(),
                remote: Some(("origin".into(), "feature".into())),
            },
        );
        let heads = git_out(bare.path(), &["branch", "--format=%(refname:short)"]);
        assert_eq!(heads.lines().collect::<Vec<_>>(), ["feature/login", "main"]);
        assert_eq!(
            git_out(
                d,
                &["rev-parse", "--abbrev-ref", "feature/login@{upstream}"]
            ),
            "origin/feature/login"
        );
        assert!(!git_out(d, &["branch"]).contains(" feature\n"));

        // local only: the upstream stays as it was
        run(
            d,
            BranchOp::Rename {
                old: "feature/login".into(),
                new: "login".into(),
                remote: None,
            },
        );
        assert_eq!(
            git_out(d, &["rev-parse", "--abbrev-ref", "login@{upstream}"]),
            "origin/feature/login"
        );
    }

    #[test]
    fn set_and_unset_upstream() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        git(d, &["branch", "topic", "main"]);
        run(
            d,
            BranchOp::SetUpstream {
                branch: "topic".into(),
                upstream: "origin/feature".into(),
            },
        );
        assert_eq!(
            git_out(d, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
            "origin/feature"
        );
        run(
            d,
            BranchOp::UnsetUpstream {
                branch: "topic".into(),
            },
        );
        let out = crate::git::run_git(
            d,
            &[
                "rev-parse".into(),
                "--abbrev-ref".into(),
                "topic@{upstream}".into(),
            ],
            None,
        );
        assert!(!out.ok, "no upstream any more");
    }

    #[test]
    fn tags_annotated_pushed_and_deleted_on_the_remote() {
        let (t, bare) = setup_with_remote();
        let d = t.path();
        run(
            d,
            BranchOp::CreateTag {
                name: "v1.0".into(),
                commit: "main".into(),
                kind: TagKind::Annotated,
                message: "First release\n\nสวัสดี".into(),
                push_to: Some("origin".into()),
            },
        );
        assert_eq!(git_out(d, &["cat-file", "-t", "v1.0"]), "tag");
        assert!(git_out(d, &["tag", "-l", "-n9", "v1.0"]).contains("สวัสดี"));
        assert_eq!(git_out(bare.path(), &["tag"]), "v1.0");

        run(
            d,
            BranchOp::CreateTag {
                name: "light".into(),
                commit: "feature".into(),
                kind: TagKind::Lightweight,
                message: String::new(),
                push_to: None,
            },
        );
        assert_eq!(git_out(d, &["cat-file", "-t", "light"]), "commit");
        git(d, &["tag", "beta"]);
        run(
            d,
            BranchOp::PushTag {
                remote: "origin".into(),
                name: "light".into(),
            },
        );
        assert_eq!(git_out(bare.path(), &["tag"]), "light\nv1.0");
        run(
            d,
            BranchOp::PushAllTags {
                remote: "origin".into(),
            },
        );
        assert_eq!(git_out(bare.path(), &["tag"]), "beta\nlight\nv1.0");
        run(
            d,
            BranchOp::DeleteRemoteTag {
                remote: "origin".into(),
                name: "light".into(),
            },
        );
        assert_eq!(git_out(bare.path(), &["tag"]), "beta\nv1.0");
        assert!(git_out(d, &["tag"]).contains("light"), "local tag stays");
    }

    #[test]
    fn merge_modes() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        // diverge main from feature
        fs::write(d.join("m.txt"), "main\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "main work"]);
        let ff_only = Op::Branch(BranchOp::Merge {
            target: "feature".into(),
            mode: MergeMode::FfOnly,
            message: None,
        })
        .run(d);
        assert!(!ff_only.ok, "diverged: can't fast-forward");

        // squash: staged, no commit, SQUASH_MSG written
        let head = git_out(d, &["rev-parse", "HEAD"]);
        run(
            d,
            BranchOp::Merge {
                target: "feature".into(),
                mode: MergeMode::Squash,
                message: None,
            },
        );
        assert_eq!(git_out(d, &["rev-parse", "HEAD"]), head);
        assert_eq!(git_out(d, &["diff", "--cached", "--name-only"]), "f.txt");
        assert!(d.join(".git/SQUASH_MSG").exists());
        git(d, &["reset", "-q", "--hard"]);

        // merge commit with our message
        run(
            d,
            BranchOp::Merge {
                target: "feature".into(),
                mode: MergeMode::NoFf,
                message: Some("Bring in the feature\n\nwith a body".into()),
            },
        );
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%P"]).split(' ').count(),
            2
        );
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%B"]),
            "Bring in the feature\n\nwith a body"
        );

        // --no-ff even when a fast-forward was possible
        git(d, &["checkout", "-q", "-b", "next", "feature"]);
        git(d, &["checkout", "-q", "feature"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "more"]);
        git(d, &["checkout", "-q", "next"]);
        run(
            d,
            BranchOp::Merge {
                target: "feature".into(),
                mode: MergeMode::FfOnly,
                message: None,
            },
        );
        assert_eq!(git_out(d, &["log", "-1", "--format=%s"]), "more");
    }

    #[test]
    fn worktree_add_lock_remove_and_prune() {
        let (t, _bare) = setup_with_remote();
        let d = t.path();
        let parent = tempfile::tempdir().unwrap();
        let wt = parent.path().join("repo-feature");
        let wt_s = wt.display().to_string();
        run(
            d,
            BranchOp::AddWorktree {
                path: wt_s.clone(),
                start: "feature".into(),
                new_branch: None,
                track: false,
            },
        );
        assert_eq!(git_out(&wt, &["branch", "--show-current"]), "feature");
        // new branch from a remote branch, tracking it
        let wt2 = parent.path().join("repo-hotfix");
        run(
            d,
            BranchOp::AddWorktree {
                path: wt2.display().to_string(),
                start: "origin/main".into(),
                new_branch: Some("hotfix/x".into()),
                track: true,
            },
        );
        assert_eq!(
            git_out(d, &["rev-parse", "--abbrev-ref", "hotfix/x@{upstream}"]),
            "origin/main"
        );

        run(
            d,
            BranchOp::LockWorktree {
                path: wt_s.clone(),
                reason: "on a USB disk".into(),
            },
        );
        assert!(git_out(d, &["worktree", "list", "--porcelain"]).contains("locked on a USB disk"));
        run(d, BranchOp::UnlockWorktree { path: wt_s.clone() });

        // dirty: refused without --force
        fs::write(wt.join("f.txt"), "changed\n").unwrap();
        let out = Op::Branch(BranchOp::RemoveWorktree {
            path: wt_s.clone(),
            force: false,
        })
        .run(d);
        assert!(!out.ok, "dirty worktree is kept");
        run(
            d,
            BranchOp::RemoveWorktree {
                path: wt_s,
                force: true,
            },
        );
        assert!(!wt.exists());

        // folder deleted by hand → prune forgets it
        fs::remove_dir_all(&wt2).unwrap();
        run(d, BranchOp::PruneWorktrees);
        assert_eq!(
            git_out(d, &["worktree", "list", "--porcelain"])
                .lines()
                .filter(|l| l.starts_with("worktree "))
                .count(),
            1
        );
    }

    #[test]
    fn names_and_command_lines() {
        let existing = ["main", "feature/a"];
        assert_eq!(name_problem("", "branch", &existing), Some(String::new()));
        assert!(name_problem("new idea", "branch", &existing).is_some());
        assert!(name_problem("bad..name", "branch", &existing).is_some());
        assert!(name_problem("x.lock", "branch", &existing).is_some());
        assert!(name_problem("main", "branch", &existing)
            .unwrap()
            .contains("already exists"));
        assert!(name_problem("feature", "branch", &existing)
            .unwrap()
            .contains("Clashes"));
        assert!(name_problem("main/x", "branch", &existing).is_some());
        assert_eq!(name_problem("feature/b", "branch", &existing), None);
        assert_eq!(name_problem("v1.2.0", "tag", &[]), None);
        assert_eq!(
            BranchOp::Merge {
                target: "feature/x".into(),
                mode: MergeMode::NoFf,
                message: Some("Merge it's done".into()),
            }
            .commands(),
            ["git merge --no-ff -m \"Merge it's done\" feature/x"]
        );
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            command_line(&args(&["commit", "-m", "it's $HOME", ""])),
            "git commit -m 'it'\\''s $HOME' ''"
        );
    }
}
