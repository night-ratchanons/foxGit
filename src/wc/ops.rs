//! Git writes of the working-copy package (`Op::Wc`). Like every `Op`, they run on the job
//! thread through the `git` CLI (so hooks, signing and credential helpers behave as in a
//! terminal) and log each command with its output for the Git console.

use crate::git::{run_git, CmdOutput};
use std::path::Path;

/// One write operation; `Op::Wc(op)` puts it in the job queue.
#[derive(Debug, Clone, PartialEq)]
pub enum WcOp {
    /// `git stash push` with the Stash dialog's options.
    StashPush {
        message: String,
        untracked: bool,
        keep_index: bool,
        /// `--staged` (git ≥ 2.35): only what is staged.
        staged: bool,
        /// Only these paths (`-- <paths>`); empty = everything.
        paths: Vec<String>,
    },
    /// `git stash apply|pop [--index] stash@{index}` — checked against `oid` first.
    StashApply {
        index: usize,
        oid: String,
        pop: bool,
        restore_index: bool,
    },
    /// `git stash drop stash@{index}` — checked against `oid` first.
    StashDrop { index: usize, oid: String },
    /// `git stash branch <branch> stash@{index}`.
    StashBranch {
        index: usize,
        oid: String,
        branch: String,
    },
    /// Store the stash commit again with a new message, then drop the old entry.
    /// (The renamed stash becomes `stash@{0}`.)
    StashRename {
        index: usize,
        oid: String,
        message: String,
    },
    /// `git restore --source=<source> -- <path>` (working copy only, the index is untouched).
    StashRestore {
        source: String,
        path: String,
        label: String,
    },
    /// Merge lines into `.gitignore` (or `.git/info/exclude`), after `git rm --cached` of
    /// `untrack` (Stop tracking and ignore).
    Ignore {
        exclude: bool,
        /// The block to merge (comments and patterns); see `ignore::merge`.
        lines: Vec<String>,
        untrack: Vec<String>,
        label: String,
    },
    /// `git format-patch -o <dir> <args…>` once per entry of `runs`.
    FormatPatch {
        dir: String,
        runs: Vec<Vec<String>>,
        count: usize,
    },
    /// `git am [--3way] <file>` (a format-patch / mbox file → commits).
    Am { file: String, three_way: bool },
    /// A custom action's shell command (already expanded and quoted).
    Shell { name: String, command: String },
}

fn stash_ref(i: usize) -> String {
    format!("stash@{{{i}}}")
}

impl WcOp {
    pub fn title(&self) -> String {
        match self {
            WcOp::StashPush { paths, staged, .. } => {
                if !paths.is_empty() {
                    format!("Stash {} file(s)", paths.len())
                } else if *staged {
                    "Stash staged changes".into()
                } else {
                    "Stash".into()
                }
            }
            WcOp::StashApply { index, pop, .. } => {
                format!("{} stash@{{{index}}}", if *pop { "Pop" } else { "Apply" })
            }
            WcOp::StashDrop { index, .. } => format!("Drop stash@{{{index}}}"),
            WcOp::StashBranch { branch, .. } => format!("Create branch {branch} from stash"),
            WcOp::StashRename { index, .. } => format!("Rename stash@{{{index}}}"),
            WcOp::StashRestore { label, .. } | WcOp::Ignore { label, .. } => label.clone(),
            WcOp::FormatPatch { count, .. } => match count {
                1 => "Create patch".into(),
                n => format!("Create {n} patches"),
            },
            WcOp::Am { .. } => "Apply patches as commits".into(),
            WcOp::Shell { name, .. } => format!("Run “{name}”"),
        }
    }

    pub fn run(&self, dir: &Path) -> CmdOutput {
        let mut log = Log::default();
        let res = self.steps(dir, &mut log);
        log.finish(res)
    }

    fn steps(&self, dir: &Path, log: &mut Log) -> Result<(), String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        match self {
            WcOp::StashPush {
                message,
                untracked,
                keep_index,
                staged,
                paths,
            } => {
                let mut c = s(&["stash", "push"]);
                if *staged {
                    c.push("--staged".into());
                } else {
                    if *untracked {
                        c.push("--include-untracked".into());
                    }
                    if *keep_index {
                        c.push("--keep-index".into());
                    }
                }
                if !message.trim().is_empty() {
                    c.push("-m".into());
                    c.push(message.trim().to_string());
                }
                if !paths.is_empty() {
                    c.push("--".into());
                    c.extend(paths.iter().cloned());
                }
                log.git(dir, &c, None)?;
            }
            WcOp::StashApply {
                index,
                oid,
                pop,
                restore_index,
            } => {
                check_stash(dir, *index, oid)?;
                let mut c = s(&["stash", if *pop { "pop" } else { "apply" }]);
                if *restore_index {
                    c.push("--index".into());
                }
                c.push(stash_ref(*index));
                log.git(dir, &c, None)?;
            }
            WcOp::StashDrop { index, oid } => {
                check_stash(dir, *index, oid)?;
                log.git(dir, &s(&["stash", "drop", &stash_ref(*index)]), None)?;
            }
            WcOp::StashBranch { index, oid, branch } => {
                check_stash(dir, *index, oid)?;
                log.git(
                    dir,
                    &s(&["stash", "branch", branch, &stash_ref(*index)]),
                    None,
                )?;
            }
            WcOp::StashRename {
                index,
                oid,
                message,
            } => {
                check_stash(dir, *index, oid)?;
                // store first: the stash commit is never left without a reference
                log.git(dir, &s(&["stash", "store", "-m", message, oid]), None)?;
                // the old entry moved one down
                check_stash(dir, index + 1, oid)?;
                log.git(dir, &s(&["stash", "drop", &stash_ref(index + 1)]), None)?;
            }
            WcOp::StashRestore { source, path, .. } => {
                log.git(
                    dir,
                    &s(&["restore", &format!("--source={source}"), "--", path]),
                    None,
                )?;
            }
            WcOp::Ignore {
                exclude,
                lines,
                untrack,
                ..
            } => {
                if !untrack.is_empty() {
                    let mut c = s(&["rm", "--cached", "-r", "-q", "--"]);
                    c.extend(untrack.iter().cloned());
                    log.git(dir, &c, None)?;
                }
                let file = if *exclude {
                    let out = run_git(dir, &s(&["rev-parse", "--git-path", "info/exclude"]), None);
                    if !out.ok {
                        return Err(out.text);
                    }
                    dir.join(out.text.trim())
                } else {
                    dir.join(".gitignore")
                };
                let old = match std::fs::read(&file) {
                    Ok(b) => String::from_utf8_lossy(&b).to_string(),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err(format!("Could not read {}: {e}", file.display())),
                };
                let (text, added) = crate::wc::ignore::merge(&old, lines);
                let name = if *exclude {
                    ".git/info/exclude"
                } else {
                    ".gitignore"
                };
                if added.is_empty() {
                    log.note(&format!("{name} already has these patterns"));
                } else {
                    if let Some(parent) = file.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    std::fs::write(&file, text)
                        .map_err(|e| format!("Could not write {name}: {e}"))?;
                    log.note(&format!("Added to {name}:\n  {}", added.join("\n  ")));
                }
            }
            WcOp::FormatPatch { dir: out, runs, .. } => {
                for args in runs {
                    let mut c = s(&["format-patch", "-o", out]);
                    c.extend(args.iter().cloned());
                    log.git(dir, &c, None)?;
                }
            }
            WcOp::Am { file, three_way } => {
                let mut c = s(&["am"]);
                if *three_way {
                    c.push("--3way".into());
                }
                c.push(file.clone());
                log.git(dir, &c, None)?;
            }
            WcOp::Shell { command, .. } => {
                log.text.push_str(&format!("$ {command}\n"));
                let out = run_shell(dir, command);
                log.output(&out.text);
                if !out.ok {
                    return Err(String::new());
                }
            }
        }
        Ok(())
    }
}

/// Make sure `stash@{index}` is still the stash the user picked (the list may have changed).
fn check_stash(dir: &Path, index: usize, oid: &str) -> Result<(), String> {
    let out = run_git(
        dir,
        &[
            "rev-parse".to_string(),
            "--verify".into(),
            "-q".into(),
            format!("{}^{{commit}}", stash_ref(index)),
        ],
        None,
    );
    if out.ok && out.text.trim() == oid {
        Ok(())
    } else {
        Err(format!(
            "stash@{{{index}}} is not the stash you picked any more (the list changed) — refresh and try again"
        ))
    }
}

/// Commands run so far with their output (what the Git console shows).
#[derive(Default)]
struct Log {
    text: String,
}

impl Log {
    fn git(&mut self, dir: &Path, args: &[String], stdin: Option<&[u8]>) -> Result<(), String> {
        self.text.push_str(&format!("$ git {}\n", args.join(" ")));
        let out = run_git(dir, args, stdin);
        self.output(&out.text);
        if out.ok {
            Ok(())
        } else {
            Err(String::new())
        }
    }

    fn output(&mut self, text: &str) {
        if !text.is_empty() {
            self.text.push_str(text);
            self.text.push('\n');
        }
    }

    fn note(&mut self, text: &str) {
        self.output(text);
    }

    fn finish(mut self, res: Result<(), String>) -> CmdOutput {
        let ok = match res {
            Ok(()) => true,
            Err(e) => {
                self.output(&e);
                false
            }
        };
        CmdOutput {
            ok,
            text: self.text.trim_end().to_string(),
        }
    }
}

/// Run a shell command line in `dir` with the login shell's PATH (custom actions).
pub fn run_shell(dir: &Path, command: &str) -> CmdOutput {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.arg("/C").raw_arg(command);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    if let Some(path) = crate::shellenv::path() {
        cmd.env("PATH", path);
    }
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("FOXGIT_REPO", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match cmd.output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            if !out.status.success() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&match out.status.code() {
                    Some(c) => format!("(exit code {c})"),
                    None => "(stopped by a signal)".into(),
                });
            }
            CmdOutput {
                ok: out.status.success(),
                text: text.trim_end().to_string(),
            }
        }
        Err(e) => CmdOutput {
            ok: false,
            text: format!("Could not start the shell: {e}"),
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::git::{Op, Repo};
    use std::fs;

    pub fn git(dir: &Path, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
        out.text
    }

    /// A repo with one commit (a.txt, b.txt).
    pub fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "one\ntwo\n").unwrap();
        fs::write(d.join("b.txt"), "bee\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        t
    }

    fn run(d: &Path, op: WcOp) -> CmdOutput {
        Op::Wc(op).run(d)
    }

    fn stash_oid(d: &Path, i: usize) -> String {
        git(d, &["rev-parse", &format!("stash@{{{i}}}")])
    }

    #[test]
    fn stash_push_options() {
        let t = setup();
        let d = t.path();
        // staged a, unstaged b, untracked n
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(d, &["add", "a.txt"]);
        fs::write(d.join("b.txt"), "bee\nbuzz\n").unwrap();
        fs::write(d.join("n ใหม่.txt"), "new\n").unwrap();

        // only the staged part
        let out = run(
            d,
            WcOp::StashPush {
                message: "staged only".into(),
                untracked: true, // ignored with --staged
                keep_index: false,
                staged: true,
                paths: vec![],
            },
        );
        assert!(out.ok, "{}", out.text);
        assert!(out.text.contains("--staged"));
        let repo = Repo::open(d).unwrap();
        let st = repo.status().unwrap();
        assert!(st.staged.is_empty());
        assert_eq!(st.unstaged.len(), 2, "b.txt and the untracked file stay");
        let list = git(d, &["stash", "list"]);
        assert!(list.contains("On main: staged only"), "{list}");

        // keep staged + untracked
        git(d, &["stash", "pop", "-q"]);
        git(d, &["add", "a.txt"]);
        let out = run(
            d,
            WcOp::StashPush {
                message: String::new(),
                untracked: true,
                keep_index: true,
                staged: false,
                paths: vec![],
            },
        );
        assert!(out.ok, "{}", out.text);
        let st = repo.status().unwrap();
        assert_eq!(st.staged.len(), 1, "staged a.txt kept");
        assert!(st.unstaged.is_empty(), "b.txt and the new file stashed");
        assert!(git(d, &["rev-parse", "-q", "--verify", "stash@{0}^3"]).len() >= 40);
        git(d, &["reset", "-q", "--hard"]);
        git(d, &["stash", "pop", "-q"]);

        // only picked paths (one untracked with spaces + Thai)
        let out = run(
            d,
            WcOp::StashPush {
                message: "picked".into(),
                untracked: true,
                keep_index: false,
                staged: false,
                paths: vec!["n ใหม่.txt".into(), "b.txt".into()],
            },
        );
        assert!(out.ok, "{}", out.text);
        let st = repo.status().unwrap();
        let left: Vec<_> = st
            .staged
            .iter()
            .chain(&st.unstaged)
            .map(|f| &f.path)
            .collect();
        assert_eq!(left, ["a.txt"]);
    }

    #[test]
    fn stash_apply_drop_branch_rename() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\nTWO\n").unwrap();
        git(d, &["add", "a.txt"]);
        git(d, &["stash", "push", "-q", "-m", "first"]);
        fs::write(d.join("b.txt"), "BEE\n").unwrap();
        git(d, &["stash", "push", "-q", "-m", "second"]);
        let first = stash_oid(d, 1);
        let second = stash_oid(d, 0);

        // a stale index is refused
        let out = run(
            d,
            WcOp::StashDrop {
                index: 0,
                oid: first.clone(),
            },
        );
        assert!(!out.ok);
        assert!(out.text.contains("list changed"), "{}", out.text);

        // rename stash@{1}: stored again on top, the old entry dropped
        let out = run(
            d,
            WcOp::StashRename {
                index: 1,
                oid: first.clone(),
                message: "On main: better name".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        let list = git(d, &["stash", "list"]);
        assert_eq!(
            list.lines().collect::<Vec<_>>(),
            [
                "stash@{0}: On main: better name",
                "stash@{1}: On main: second"
            ]
        );
        assert_eq!(stash_oid(d, 0), first);
        assert_eq!(stash_oid(d, 1), second);

        // apply with --index restores the staged state
        let out = run(
            d,
            WcOp::StashApply {
                index: 0,
                oid: first.clone(),
                pop: true,
                restore_index: true,
            },
        );
        assert!(out.ok, "{}", out.text);
        let st = Repo::open(d).unwrap().status().unwrap();
        assert_eq!(st.staged.len(), 1);
        assert_eq!(git(d, &["stash", "list"]).lines().count(), 1);
        git(d, &["reset", "-q", "--hard"]);

        // branch from the remaining stash
        let out = run(
            d,
            WcOp::StashBranch {
                index: 0,
                oid: second.clone(),
                branch: "from-stash".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert_eq!(git(d, &["branch", "--show-current"]), "from-stash");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "BEE\n");
        assert_eq!(git(d, &["stash", "list"]), "");
    }

    #[test]
    fn stash_pop_conflict_keeps_the_stash() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\nstashed\n").unwrap();
        git(d, &["stash", "push", "-q"]);
        let oid = stash_oid(d, 0);
        fs::write(d.join("a.txt"), "one\ncommitted\n").unwrap();
        git(d, &["commit", "-q", "-am", "conflicting"]);
        let out = run(
            d,
            WcOp::StashApply {
                index: 0,
                oid: oid.clone(),
                pop: true,
                restore_index: false,
            },
        );
        assert!(!out.ok);
        assert!(out.text.contains("CONFLICT"), "{}", out.text);
        // the conflict shows up for the conflict view, and the stash is still there
        let st = Repo::open(d).unwrap().status().unwrap();
        assert!(st
            .unstaged
            .iter()
            .any(|f| f.path == "a.txt" && f.kind == crate::git::ChangeKind::Conflicted));
        assert_eq!(stash_oid(d, 0), oid);
    }

    #[test]
    fn stash_restore_file_and_drop() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\nchanged\n").unwrap();
        fs::write(d.join("new file.txt"), "untracked\n").unwrap();
        git(d, &["stash", "push", "-q", "-u", "-m", "both"]);
        let oid = stash_oid(d, 0);
        let untracked = git(d, &["rev-parse", "stash@{0}^3"]);
        let out = run(
            d,
            WcOp::StashRestore {
                source: oid.clone(),
                path: "a.txt".into(),
                label: "Restore a.txt".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            fs::read_to_string(d.join("a.txt")).unwrap(),
            "one\nchanged\n"
        );
        let out = run(
            d,
            WcOp::StashRestore {
                source: untracked,
                path: "new file.txt".into(),
                label: "Restore".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            fs::read_to_string(d.join("new file.txt")).unwrap(),
            "untracked\n"
        );
        // the index is untouched: a.txt modified but unstaged
        let st = Repo::open(d).unwrap().status().unwrap();
        assert!(st.staged.is_empty());
        let out = run(d, WcOp::StashDrop { index: 0, oid });
        assert!(out.ok, "{}", out.text);
        assert_eq!(git(d, &["stash", "list"]), "");
    }

    #[test]
    fn ignore_and_untrack() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("debug.log"), "x\n").unwrap();
        let out = run(
            d,
            WcOp::Ignore {
                exclude: false,
                lines: vec!["*.log".into()],
                untrack: vec![],
                label: "Ignore".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert_eq!(fs::read_to_string(d.join(".gitignore")).unwrap(), "*.log\n");
        // same again: nothing added
        let out = run(
            d,
            WcOp::Ignore {
                exclude: false,
                lines: vec!["*.log".into()],
                untrack: vec![],
                label: "Ignore".into(),
            },
        );
        assert!(out.text.contains("already"), "{}", out.text);
        // only for me
        fs::write(d.join("notes.md"), "mine\n").unwrap();
        let out = run(
            d,
            WcOp::Ignore {
                exclude: true,
                lines: vec!["/notes.md".into()],
                untrack: vec![],
                label: "Ignore".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        let st = Repo::open(d).unwrap().status().unwrap();
        let paths: Vec<_> = st.unstaged.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [".gitignore"], "debug.log and notes.md ignored");
        // stop tracking a tracked file
        let out = run(
            d,
            WcOp::Ignore {
                exclude: false,
                lines: vec!["/b.txt".into()],
                untrack: vec!["b.txt".into()],
                label: "Stop tracking".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert!(d.join("b.txt").exists(), "the file stays on disk");
        let st = Repo::open(d).unwrap().status().unwrap();
        assert!(st
            .staged
            .iter()
            .any(|f| f.path == "b.txt" && f.kind == crate::git::ChangeKind::Deleted));
        assert!(fs::read_to_string(d.join(".gitignore"))
            .unwrap()
            .contains("/b.txt"));
    }

    #[test]
    fn shell_runs_in_the_repo() {
        let t = setup();
        let d = t.path();
        let out = run(
            d,
            WcOp::Shell {
                name: "list".into(),
                command: "ls a.txt && echo 'ok there'".into(),
            },
        );
        assert!(out.ok, "{}", out.text);
        assert!(out.text.contains("a.txt") && out.text.contains("ok there"));
        let out = run(
            d,
            WcOp::Shell {
                name: "fail".into(),
                command: "echo nope >&2; exit 3".into(),
            },
        );
        assert!(!out.ok);
        assert!(out.text.contains("nope") && out.text.contains("exit code 3"));
    }
}
