//! Checkpoints of an agent's copy of the repository, taken before every message (like Claude
//! Code's /rewind, Cursor's and Conductor's turn-by-turn rollback): HEAD + a commit of the
//! whole working tree, built in a throw-away index so the worktree's own index isn't touched.
//! Restoring is `Op::AgentRestore`.

use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    /// Chat lines before the message it was taken for.
    pub log_len: usize,
    pub head: String,
    pub snapshot: String,
    /// Kept so `git gc` doesn't drop the snapshot.
    pub ref_name: String,
}

fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String, String> {
    let mut c = Command::new("git");
    c.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("GIT_AUTHOR_NAME", "FoxLayers")
        .env("GIT_AUTHOR_EMAIL", "foxgit@localhost")
        .env("GIT_COMMITTER_NAME", "FoxLayers")
        .env("GIT_COMMITTER_EMAIL", "foxgit@localhost");
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let o = c.output().map_err(|e| format!("git: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// Snapshot the worktree as it is now. `ref_base` names the refs (one per chat).
pub fn take(
    worktree: &Path,
    ref_base: &str,
    n: usize,
    log_len: usize,
) -> Result<Checkpoint, String> {
    let head = git(worktree, &["rev-parse", "HEAD"], None)?;
    let idx = std::env::temp_dir().join(format!(
        "foxgit-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let result = (|| {
        git(worktree, &["read-tree", "HEAD"], Some(&idx))?;
        git(worktree, &["add", "-A"], Some(&idx))?;
        let tree = git(worktree, &["write-tree"], Some(&idx))?;
        git(
            worktree,
            &[
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                "FoxLayers checkpoint",
            ],
            None,
        )
    })();
    let _ = std::fs::remove_file(&idx);
    let snapshot = result?;
    let ref_name = format!("refs/foxgit/checkpoints/{ref_base}/{n}");
    git(worktree, &["update-ref", &ref_name, &snapshot], None)?;
    Ok(Checkpoint {
        log_len,
        head,
        snapshot,
        ref_name,
    })
}

/// Drop the refs that keep a chat's checkpoints alive.
pub fn forget(repo: &Path, checkpoints: &[Checkpoint]) {
    for c in checkpoints {
        let _ = git(repo, &["update-ref", "-d", &c.ref_name], None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Op;
    use std::fs;

    fn g(d: &Path, args: &[&str]) {
        git(d, args, None).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    }

    #[test]
    fn restore_brings_back_uncommitted_new_and_deleted_files() {
        let t = tempfile::tempdir().unwrap();
        let m = t.path();
        g(m, &["init", "-q", "-b", "main"]);
        fs::write(m.join("a.txt"), "one\n").unwrap();
        fs::write(m.join("gone.txt"), "x\n").unwrap();
        g(m, &["add", "."]);
        g(m, &["commit", "-q", "-m", "base"]);
        // the agent's copy: a linked worktree, like the app makes (a project's own folder is
        // never reset)
        let w = tempfile::tempdir().unwrap();
        let wt = w.path().join("task");
        g(
            m,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/x",
                &wt.display().to_string(),
                "main",
            ],
        );
        let d = wt.as_path();
        // state at the checkpoint: a.txt edited (uncommitted), new.txt untracked, gone.txt deleted
        fs::write(d.join("a.txt"), "one\ntwo\n").unwrap();
        fs::write(d.join("new.txt"), "new\n").unwrap();
        fs::remove_file(d.join("gone.txt")).unwrap();
        g(d, &["add", "a.txt"]); // something staged too
        let cp = take(d, "task-1", 0, 3).unwrap();
        assert_eq!(cp.log_len, 3);
        // the worktree's own index wasn't touched: new.txt is still untracked
        assert!(git(d, &["status", "--porcelain"], None)
            .unwrap()
            .contains("?? new.txt"));

        // then the agent does more: commits, edits, adds and removes files
        fs::write(d.join("a.txt"), "rewritten\n").unwrap();
        fs::write(d.join("later.txt"), "later\n").unwrap();
        g(d, &["add", "-A"]);
        g(d, &["commit", "-q", "-m", "agent"]);
        fs::write(d.join("scratch.txt"), "tmp\n").unwrap();

        let out = Op::AgentRestore {
            worktree: d.display().to_string(),
            head: cp.head.clone(),
            snapshot: cp.snapshot.clone(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git(d, &["rev-parse", "HEAD"], None).unwrap(), cp.head);
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\ntwo\n");
        assert!(d.join("new.txt").exists());
        assert!(!d.join("gone.txt").exists());
        assert!(!d.join("later.txt").exists());
        assert!(!d.join("scratch.txt").exists());
        let status = git(d, &["status", "--porcelain"], None).unwrap();
        assert!(
            status.contains("M a.txt")
                && status.contains("?? new.txt")
                && status.contains("D gone.txt"),
            "{status}"
        );

        forget(d, std::slice::from_ref(&cp));
        assert!(git(d, &["rev-parse", "--verify", "--quiet", &cp.ref_name], None).is_err());
    }
}
