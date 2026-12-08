//! Patches: what a patch file touches (preview before applying), whether it's a
//! `git format-patch` mailbox (→ `git am`), planning `git format-patch` runs for picked commits,
//! and working-copy diffs as patch text (libgit2). Parsing is pure and unit-tested.

use git2::{DiffFormat, DiffOptions, Oid, Repository};

/// A file a patch changes, with its line counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// "new" / "deleted" / "renamed" / "binary" / "" (modified).
    pub what: &'static str,
}

/// What's in a patch file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: Vec<Touched>,
    /// Mails in a `git format-patch` mailbox (0 = a plain diff).
    pub commits: usize,
    /// Commit subjects (mailbox only).
    pub subjects: Vec<String>,
}

fn unquote(p: &str) -> String {
    let p = p.trim();
    // git quotes paths with special characters: "a/caf\303\251.txt"
    if let Some(inner) = p.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        let mut bytes = Vec::new();
        let mut it = inner.bytes().peekable();
        while let Some(b) = it.next() {
            if b != b'\\' {
                bytes.push(b);
                continue;
            }
            match it.next() {
                Some(b'n') => bytes.push(b'\n'),
                Some(b't') => bytes.push(b'\t'),
                Some(d @ b'0'..=b'7') => {
                    let mut v = (d - b'0') as u32;
                    for _ in 0..2 {
                        if let Some(&n @ b'0'..=b'7') = it.peek() {
                            v = v * 8 + (n - b'0') as u32;
                            it.next();
                        }
                    }
                    bytes.push(v as u8);
                }
                Some(o) => bytes.push(o),
                None => {}
            }
        }
        return String::from_utf8_lossy(&bytes).to_string();
    }
    p.to_string()
}

/// Old / new line counts of a hunk header `@@ -a,b +c,d @@` (a missing count is 1).
fn hunk_counts(line: &str) -> (usize, usize) {
    let mut parts = line.split_whitespace().skip(1);
    let count = |p: Option<&str>| {
        p.map(|r| match r[1..].split_once(',') {
            Some((_, n)) => n.parse().unwrap_or(0),
            None => 1,
        })
        .unwrap_or(0)
    };
    (count(parts.next()), count(parts.next()))
}

fn strip_side(p: &str) -> String {
    let p = unquote(p);
    match p.split_once('/') {
        Some(("a" | "b", rest)) => rest.to_string(),
        _ => p,
    }
}

/// What `git apply` should get from a patch file: once the first hunk has been read, only
/// diff lines are kept — mail signatures (`-- ` + git version), the next mail's headers and
/// message are dropped, since `git apply --recount` (what `Op::ApplyPatch` runs) would read the
/// signature's `-- ` as a removed line and warn about the rest. Hunk lines are never touched.
pub fn diff_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut left = (0usize, 0usize);
    let mut keep = true;
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches(['\n', '\r']);
        if left != (0, 0) {
            match l.as_bytes().first() {
                Some(b'+') => left.1 = left.1.saturating_sub(1),
                Some(b'-') => left.0 = left.0.saturating_sub(1),
                Some(b'\\') => {}
                _ => {
                    left.0 = left.0.saturating_sub(1);
                    left.1 = left.1.saturating_sub(1);
                }
            }
            out.push_str(line);
            if left == (0, 0) {
                keep = false;
            }
            continue;
        }
        if l.starts_with("diff --git ") || l.starts_with("--- ") || l.starts_with("@@") {
            keep = true;
        }
        if l.starts_with("@@") {
            left = hunk_counts(l);
        }
        // "\ No newline at end of file" right after a hunk
        if keep || l.starts_with('\\') {
            out.push_str(line);
        }
    }
    out
}

/// Read a patch / mailbox: files touched (with +/− counts) and the commits in it.
pub fn summarize(text: &str) -> Summary {
    let mut s = Summary::default();
    let mut cur: Option<Touched> = None;
    let mut in_hunk = false;
    let mut in_headers = false;
    // old / new lines still to come in the current hunk
    let mut left = (0usize, 0usize);
    let mut had_hunk = false;
    let flush = |cur: &mut Option<Touched>, s: &mut Summary| {
        if let Some(t) = cur.take() {
            match s.files.iter_mut().find(|f| f.path == t.path) {
                // a mailbox may change the same file in several commits
                Some(f) => {
                    f.added += t.added;
                    f.removed += t.removed;
                }
                None => s.files.push(t),
            }
        }
    };
    for line in text.lines() {
        if line.starts_with("From ")
            && line.len() > 45
            && line[5..45].bytes().all(|b| b.is_ascii_hexdigit())
        {
            flush(&mut cur, &mut s);
            s.commits += 1;
            in_hunk = false;
            in_headers = true;
            continue;
        }
        if in_headers {
            if let Some(subj) = line.strip_prefix("Subject: ") {
                let subj = match subj.strip_prefix('[') {
                    Some(rest) if rest.starts_with("PATCH") => {
                        rest.split_once("] ").map(|x| x.1).unwrap_or(rest)
                    }
                    _ => subj,
                };
                s.subjects.push(subj.trim().to_string());
            }
            if line.is_empty() {
                in_headers = false;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush(&mut cur, &mut s);
            in_hunk = false;
            had_hunk = false;
            // "a/x b/x" — take the b side (split in the middle when paths have spaces)
            let path = match rest.rfind(" b/") {
                Some(i) => strip_side(&rest[i + 1..]),
                None => strip_side(rest.split_whitespace().last().unwrap_or("")),
            };
            cur = Some(Touched {
                path,
                added: 0,
                removed: 0,
                what: "",
            });
            continue;
        }
        if line.starts_with("--- ") && !in_hunk && (cur.is_none() || had_hunk) {
            // a plain `diff -u` without the git header
            flush(&mut cur, &mut s);
            had_hunk = false;
            cur = Some(Touched {
                path: String::new(),
                added: 0,
                removed: 0,
                what: "",
            });
        }
        let Some(t) = cur.as_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            had_hunk = true;
            left = hunk_counts(line);
            in_hunk = left != (0, 0);
            continue;
        }
        if !in_hunk {
            if let Some(p) = line.strip_prefix("+++ ") {
                let p = p.split('\t').next().unwrap_or(p);
                if p.trim() != "/dev/null" {
                    t.path = strip_side(p);
                }
            } else if let Some(p) = line.strip_prefix("--- ") {
                let p = p.split('\t').next().unwrap_or(p);
                if t.path.is_empty() && p.trim() != "/dev/null" {
                    t.path = strip_side(p);
                }
            } else if line.starts_with("new file mode") {
                t.what = "new";
            } else if line.starts_with("deleted file mode") {
                t.what = "deleted";
            } else if let Some(p) = line.strip_prefix("rename to ") {
                t.what = "renamed";
                t.path = unquote(p);
            } else if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
                t.what = "binary";
            }
            continue;
        }
        // count down the hunk's lines, so a mail signature ("-- ") after it isn't a removal
        match line.as_bytes().first() {
            Some(b'+') => {
                t.added += 1;
                left.1 = left.1.saturating_sub(1);
            }
            Some(b'-') => {
                t.removed += 1;
                left.0 = left.0.saturating_sub(1);
            }
            Some(b'\\') => {}
            _ => {
                left.0 = left.0.saturating_sub(1);
                left.1 = left.1.saturating_sub(1);
            }
        }
        if left == (0, 0) {
            in_hunk = false;
        }
    }
    flush(&mut cur, &mut s);
    s.files.retain(|f| !f.path.is_empty());
    s
}

/// `git format-patch` argument lists for these commits (oldest first). A linear chain becomes
/// one numbered series (`A^..B`, or `--root B` from the first commit); anything else one patch
/// per commit, numbered in order. `stdout` = for the clipboard.
pub fn format_patch_runs(repo: &Repository, shas: &[String], stdout: bool) -> Vec<Vec<String>> {
    let oids: Vec<Oid> = shas.iter().filter_map(|s| Oid::from_str(s).ok()).collect();
    let parent = |o: Oid| {
        repo.find_commit(o).ok().and_then(|c| {
            (c.parent_count() == 1)
                .then(|| c.parent_id(0).ok())
                .flatten()
        })
    };
    let roots = |o: Oid| repo.find_commit(o).is_ok_and(|c| c.parent_count() == 0);
    let linear = oids.len() > 1 && oids.windows(2).all(|w| parent(w[1]) == Some(w[0]));
    let extra = |mut v: Vec<String>| {
        if stdout {
            v.insert(0, "--stdout".into());
        }
        v
    };
    if linear {
        let first = oids[0];
        let last = oids[oids.len() - 1].to_string();
        return vec![extra(if roots(first) {
            vec!["--root".into(), last]
        } else {
            vec![format!("{first}^..{last}")]
        })];
    }
    oids.iter()
        .enumerate()
        .map(|(i, o)| {
            let mut v = vec!["-1".into(), o.to_string()];
            if roots(*o) {
                v.insert(0, "--root".into());
            }
            if !stdout && oids.len() > 1 {
                v.insert(0, (i + 1).to_string());
                v.insert(0, "--start-number".into());
            }
            extra(v)
        })
        .collect()
}

/// Commits from `sha` up to HEAD, oldest first, without merges (for "this and newer").
pub fn commits_to_head(repo: &Repository, sha: &str) -> Vec<String> {
    let (Ok(oid), Ok(head)) = (
        Oid::from_str(sha),
        repo.head().and_then(|h| h.peel_to_commit()),
    ) else {
        return Vec::new();
    };
    if oid != head.id() && !repo.graph_descendant_of(head.id(), oid).unwrap_or(false) {
        return Vec::new();
    }
    let Ok(mut walk) = repo.revwalk() else {
        return Vec::new();
    };
    let _ = walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE);
    let _ = walk.push(head.id());
    if let Ok(c) = repo.find_commit(oid) {
        for p in c.parent_ids() {
            let _ = walk.hide(p);
        }
    }
    walk.filter_map(Result::ok)
        .filter(|o| repo.find_commit(*o).is_ok_and(|c| c.parent_count() <= 1))
        .take(500)
        .map(|o| o.to_string())
        .collect()
}

/// The staged (index vs HEAD) or unstaged (working copy vs index, new files included) diff of
/// `paths` as a patch `git apply` takes (binary changes included).
pub fn working_diff(repo: &Repository, staged: bool, paths: &[String]) -> Result<String, String> {
    let mut opts = DiffOptions::new();
    opts.show_binary(true).disable_pathspec_match(true);
    for p in paths {
        opts.pathspec(p);
    }
    let diff = if staged {
        let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_index(head.as_ref(), None, Some(&mut opts))
    } else {
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        repo.diff_index_to_workdir(None, Some(&mut opts))
    }
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    print_patch(&diff, &mut out)?;
    if out.is_empty() {
        return Err("No changes in the picked files".into());
    }
    String::from_utf8(out)
        .map_err(|_| "The diff isn't UTF-8 text — it can't go on the clipboard".into())
}

fn print_patch(diff: &git2::Diff, out: &mut Vec<u8>) -> Result<(), String> {
    diff.print(DiffFormat::Patch, |_, _, line| {
        if matches!(line.origin(), '+' | '-' | ' ') {
            out.push(line.origin() as u8);
        }
        out.extend_from_slice(line.content());
        true
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// A stash as one patch: its changes to tracked files, then its untracked files as new files.
pub fn stash_diff(repo: &Repository, oid: Oid) -> Result<String, String> {
    let e = |e: git2::Error| e.message().to_string();
    let w = repo.find_commit(oid).map_err(e)?;
    let base = w.parent(0).map_err(e)?;
    let mut opts = DiffOptions::new();
    opts.show_binary(true);
    let mut out = Vec::new();
    let diff = repo
        .diff_tree_to_tree(
            Some(&base.tree().map_err(e)?),
            Some(&w.tree().map_err(e)?),
            Some(&mut opts),
        )
        .map_err(e)?;
    print_patch(&diff, &mut out)?;
    if let Ok(u) = w.parent(2) {
        let diff = repo
            .diff_tree_to_tree(None, Some(&u.tree().map_err(e)?), Some(&mut opts))
            .map_err(e)?;
        print_patch(&diff, &mut out)?;
    }
    if out.is_empty() {
        return Err("This stash has no changes".into());
    }
    String::from_utf8(out)
        .map_err(|_| "The stash isn't UTF-8 text — it can't go on the clipboard".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{run_git, Op};
    use crate::wc::ops::tests::{git, setup};
    use std::fs;
    use std::path::Path;

    const MBOX: &str = "From 1234567890abcdef1234567890abcdef12345678 Mon Sep 17 00:00:00 2001
From: Tester <t@example.com>
Date: Mon, 1 Jan 2024 00:00:00 +0000
Subject: [PATCH 1/2] Add greeting

---
 hello.txt | 1 +
 1 file changed, 1 insertion(+)
 create mode 100644 hello.txt

diff --git a/hello.txt b/hello.txt
new file mode 100644
index 0000000..ce01362
--- /dev/null
+++ b/hello.txt
@@ -0,0 +1 @@
+hello
--
2.50.1

From abcdefabcdefabcdefabcdefabcdefabcdefabcd Mon Sep 17 00:00:00 2001
From: Tester <t@example.com>
Subject: [PATCH 2/2] Edit a and remove b

---
diff --git a/a.txt b/a.txt
index 1..2 100644
--- a/a.txt
+++ b/a.txt
@@ -1,2 +1,2 @@
 one
-two
+TWO
diff --git a/b c.txt b/b c.txt
deleted file mode 100644
--- a/b c.txt
+++ /dev/null
@@ -1 +0,0 @@
-bee
--
2.50.1
";

    #[test]
    fn reads_a_mailbox() {
        let s = summarize(MBOX);
        assert_eq!(s.commits, 2);
        assert_eq!(s.subjects, ["Add greeting", "Edit a and remove b"]);
        assert_eq!(
            s.files,
            [
                Touched {
                    path: "hello.txt".into(),
                    added: 1,
                    removed: 0,
                    what: "new"
                },
                Touched {
                    path: "a.txt".into(),
                    added: 1,
                    removed: 1,
                    what: ""
                },
                Touched {
                    path: "b c.txt".into(),
                    added: 0,
                    removed: 1,
                    what: "deleted"
                },
            ]
        );
    }

    #[test]
    fn keeps_only_the_diff_parts() {
        let mbox = MBOX.replace("\n--\n2.50.1\n", "\n-- \n2.50.1\n");
        let clean = diff_only(&mbox);
        assert!(!clean.contains("2.50.1"));
        assert!(
            !clean.contains("Edit a and remove b"),
            "the second mail's header"
        );
        assert!(
            clean.starts_with("From 1234"),
            "text before the first hunk stays"
        );
        assert!(clean.contains("-bee\n"));
        assert_eq!(summarize(&clean).files, summarize(&mbox).files);
        let nl = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file\n";
        assert_eq!(diff_only(nl), nl);
        // a removed line "- " inside a hunk stays
        let p = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n-- \n x\n";
        assert_eq!(diff_only(p), p);
    }

    #[test]
    fn reads_plain_diffs() {
        let s = summarize(
            "--- a/x.txt\t2024-01-01\n+++ b/x.txt\t2024-01-02\n@@ -1 +1,2 @@\n x\n+y\n--- y.txt\n+++ y.txt\n@@ -1 +1 @@\n-old\n+new\n",
        );
        assert_eq!(s.commits, 0);
        assert_eq!(s.files.len(), 2);
        assert_eq!((s.files[0].path.as_str(), s.files[0].added), ("x.txt", 1));
        assert_eq!((s.files[1].path.as_str(), s.files[1].removed), ("y.txt", 1));
        let s = summarize("diff --git \"a/caf\\303\\251.txt\" \"b/caf\\303\\251.txt\"\nindex 1..2\nGIT binary patch\nliteral 1\n");
        assert_eq!(s.files[0].path, "café.txt");
        assert_eq!(s.files[0].what, "binary");
        assert!(summarize("hello\n").files.is_empty());
    }

    fn commit(d: &Path, file: &str, text: &str, msg: &str) -> String {
        fs::write(d.join(file), text).unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", msg]);
        git(d, &["rev-parse", "HEAD"])
    }

    #[test]
    fn format_patch_then_am_round_trip() {
        let t = setup();
        let d = t.path();
        let root = git(d, &["rev-parse", "HEAD"]);
        let c1 = commit(d, "a.txt", "one\nTWO\n", "edit a");
        let c2 = commit(d, "ใหม่.txt", "สวัสดี\n", "add thai file");
        let repo = Repository::open(d).unwrap();
        assert_eq!(commits_to_head(&repo, &c1), [c1.clone(), c2.clone()]);
        assert_eq!(commits_to_head(&repo, &root).len(), 3);

        // a linear range = one series
        let runs = format_patch_runs(&repo, &[c1.clone(), c2.clone()], false);
        assert_eq!(runs, [vec![format!("{c1}^..{c2}")]]);
        // the root commit alone
        let runs = format_patch_runs(&repo, std::slice::from_ref(&root), false);
        assert_eq!(
            runs,
            [vec!["--root".to_string(), "-1".into(), root.clone()]]
        );
        // not linear: one numbered patch each
        let runs = format_patch_runs(&repo, &[root.clone(), c2.clone()], false);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[1][..2], ["--start-number".to_string(), "2".into()]);

        let out_dir = tempfile::tempdir().unwrap();
        let runs = format_patch_runs(&repo, &[c1.clone(), c2.clone()], false);
        let out = Op::Wc(crate::wc::WcOp::FormatPatch {
            dir: out_dir.path().display().to_string(),
            runs,
            count: 2,
        })
        .run(d);
        assert!(out.ok, "{}", out.text);
        let mut files: Vec<_> = fs::read_dir(out_dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        assert_eq!(files.len(), 2);
        assert!(files[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("0001-edit-a"));

        // copy as patch (stdout) = the same mailbox
        let mut args = vec!["format-patch".to_string()];
        args.extend(format_patch_runs(&repo, &[c1.clone(), c2.clone()], true).remove(0));
        let mbox = run_git(d, &args, None);
        assert!(mbox.ok, "{}", mbox.text);
        let s = summarize(&mbox.text);
        assert_eq!(s.commits, 2);
        assert_eq!(s.subjects, ["edit a", "add thai file"]);

        // apply them on a branch from the root: first into the working copy (Op::ApplyPatch,
        // which recounts hunks — so without the mail signatures), then as commits with git am
        git(d, &["checkout", "-q", "-b", "other", &root]);
        let out = Op::ApplyPatch {
            patch: diff_only(&format!("{}\n", mbox.text)).into_bytes(),
            cached: false,
            reverse: false,
            zero_context: false,
            label: "Apply".into(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert!(!out.text.contains("warning"), "{}", out.text);
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "one\nTWO\n");
        git(d, &["checkout", "--", "a.txt"]);
        fs::remove_file(d.join("ใหม่.txt")).unwrap();
        let all = out_dir.path().join("all.mbox");
        fs::write(&all, &mbox.text).unwrap();
        let out = Op::Wc(crate::wc::WcOp::Am {
            file: all.display().to_string(),
            three_way: true,
        })
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            git(d, &["log", "--format=%s", "-2"]),
            "add thai file\nedit a"
        );
        assert_eq!(fs::read_to_string(d.join("ใหม่.txt")).unwrap(), "สวัสดี\n");
    }

    #[test]
    fn am_stops_on_a_conflict_and_aborts() {
        let t = setup();
        let d = t.path();
        let root = git(d, &["rev-parse", "HEAD"]);
        let c1 = commit(d, "a.txt", "one\nTWO\n", "edit a");
        let mbox = run_git(
            d,
            &["format-patch".into(), "--stdout".into(), "-1".into(), c1],
            None,
        );
        git(d, &["checkout", "-q", "-b", "other", &root]);
        commit(d, "a.txt", "one\nzwei\n", "conflicting edit");
        let f = d.join("x.patch");
        fs::write(&f, &mbox.text).unwrap();
        let out = Op::Wc(crate::wc::WcOp::Am {
            file: f.display().to_string(),
            three_way: true,
        })
        .run(d);
        assert!(!out.ok);
        let repo = Repository::open(d).unwrap();
        assert_eq!(
            crate::git::Sequence::of(repo.state()),
            Some(crate::git::Sequence::Am)
        );
        let out = Op::Abort(crate::git::Sequence::Am).run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(crate::git::Sequence::of(repo.state()), None);
    }

    #[test]
    fn working_diff_applies_elsewhere() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(d.join("new ไฟล์.txt"), "fresh\n").unwrap();
        fs::write(d.join("b.txt"), "changed\n").unwrap();
        let repo = Repository::open(d).unwrap();
        let patch = working_diff(&repo, false, &["a.txt".into(), "new ไฟล์.txt".into()]).unwrap();
        let s = summarize(&patch);
        assert_eq!(s.files.len(), 2, "{patch}");
        assert!(!patch.contains("changed"), "b.txt wasn't picked");
        // undo, then apply the copied patch through the existing Op::ApplyPatch
        git(d, &["checkout", "--", "a.txt"]);
        fs::remove_file(d.join("new ไฟล์.txt")).unwrap();
        let out = Op::ApplyPatch {
            patch: patch.into_bytes(),
            cached: false,
            reverse: false,
            zero_context: false,
            label: "Apply patch".into(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(
            fs::read_to_string(d.join("new ไฟล์.txt")).unwrap(),
            "fresh\n"
        );
        assert!(
            working_diff(&repo, true, &["a.txt".into()]).is_err(),
            "nothing staged"
        );

        // a stash with an untracked part as one patch
        git(d, &["checkout", "--", "a.txt", "b.txt"]);
        git(d, &["stash", "push", "-q", "-u"]);
        let repo = Repository::open(d).unwrap();
        let oid = repo.refname_to_id("refs/stash").unwrap();
        let patch = stash_diff(&repo, oid).unwrap();
        let s = summarize(&patch);
        assert_eq!(s.files.len(), 1, "{patch}");
        assert_eq!(s.files[0].path, "new ไฟล์.txt");
        assert_eq!(s.files[0].what, "new");
    }
}
