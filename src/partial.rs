//! Hunk / line staging for files that are **new** (every line `+`: untracked, or newly added in
//! the index) or **deleted** (every line `-`). `FileDiff::build_patch` covers modified files;
//! these need their own patch shapes because one side of the change has no file at all:
//!
//! * **Create** — the target (index or working copy) has no such file and should get one that
//!   holds exactly the selected lines: a `new file mode` patch (`--- /dev/null`) whose post-image
//!   is those lines. Used to stage lines of an untracked file, unstage lines of a staged
//!   deletion and restore (discard the removal of) lines of a deleted file.
//! * **Remove** — the target holds the whole file and should lose the selected lines: a plain
//!   modification patch over the whole file, unselected lines as context. Used to unstage lines
//!   of a newly added file, discard lines of an untracked file and stage lines of a deletion.
//!
//! Why not `git add -N` (intent-to-add) followed by the usual patch: that is two commands — a
//! failure in between leaves an empty "new file" in the index — and `git apply --cached` on
//! intent-to-add entries has misbehaved across git versions. A single `git apply` of a
//! self-contained patch either applies completely or changes nothing, and it keeps the bytes
//! exactly (CRLF, a missing final newline, non-UTF-8 text all ride along in `DiffLine::raw`).
//!
//! When every line is selected the whole file is staged / unstaged / discarded instead: a
//! "Remove" of every line would leave an empty file where the user means "no file at all".

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{ChangeKind, DiffTarget, FileDiff, LineKind, Op};

/// What to do with the selected lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Stage,
    Unstage,
    Discard,
}

/// A diff whose every changed line is an addition (new file) or a removal (deleted file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    New,
    Deleted,
}

/// How to carry out a partial operation.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// Every changed line is selected: stage / unstage / discard the whole file.
    Whole,
    /// `git apply [--cached] -` with this patch (never reversed: it is built the right way round).
    Apply { patch: Vec<u8>, cached: bool },
}

/// Regular file (not a symlink / submodule): `0o100644` or `0o100755`.
fn regular(mode: u32) -> bool {
    mode == 0o100644 || mode == 0o100755
}

/// New / deleted text file that can be staged by line.
pub fn shape(diff: &FileDiff) -> Option<Shape> {
    if diff.binary || diff.truncated || diff.hunks.is_empty() {
        return None;
    }
    let (shape, other) = match diff.delta? {
        ChangeKind::Added | ChangeKind::Untracked if regular(diff.modes.1) => {
            (Shape::New, LineKind::Removed)
        }
        ChangeKind::Deleted if regular(diff.modes.0) => (Shape::Deleted, LineKind::Added),
        _ => return None,
    };
    // context lines can't exist when one side is empty; be strict anyway
    let clean = diff
        .lines
        .iter()
        .all(|l| l.kind != other && l.kind != LineKind::Context);
    clean.then_some(shape)
}

/// The patch (or whole-file operation) that applies `act` to the selected lines of the given
/// hunks. `None` when nothing is selected or the diff isn't a new / deleted file.
pub fn plan(
    diff: &FileDiff,
    hunks: &[usize],
    selected: &dyn Fn(usize) -> bool,
    act: Act,
) -> Option<Plan> {
    let shape = shape(diff)?;
    let kind = match shape {
        Shape::New => LineKind::Added,
        Shape::Deleted => LineKind::Removed,
    };
    let mut sel = vec![false; diff.lines.len()];
    let mut picked = 0usize;
    for h in hunks.iter().filter_map(|&h| diff.hunks.get(h)) {
        for i in h.header + 1..h.end.min(diff.lines.len()) {
            if diff.lines[i].kind == kind && !sel[i] && selected(i) {
                sel[i] = true;
                picked += 1;
            }
        }
    }
    if picked == 0 {
        return None;
    }
    let all = diff.lines.iter().filter(|l| l.kind == kind).count();
    if picked == all {
        return Some(Plan::Whole);
    }
    let (path, mode) = match shape {
        Shape::New => (&diff.new_path, diff.modes.1),
        Shape::Deleted => (&diff.old_path, diff.modes.0),
    };
    // Where the file is missing, it gets the selected lines; where it exists, it loses them.
    let create = matches!(
        (shape, act),
        (Shape::New, Act::Stage) | (Shape::Deleted, Act::Unstage | Act::Discard)
    );
    let patch = if create {
        create_patch(diff, path, mode, kind, &sel)
    } else {
        remove_patch(diff, path, kind, &sel)
    };
    Some(Plan::Apply {
        patch,
        cached: act != Act::Discard,
    })
}

/// `a/<path>` for a patch header, C-quoted the way git writes it when the path has a quote,
/// backslash or control character (bytes ≥ 0x80 — UTF-8, Thai … — stay as they are).
fn header_path(prefix: &str, path: &[u8]) -> Vec<u8> {
    let special = |b: u8| b == b'"' || b == b'\\' || b < 0x20 || b == 0x7f;
    let mut out = Vec::with_capacity(path.len() + 4);
    if !path.iter().any(|&b| special(b)) {
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(path);
        return out;
    }
    out.push(b'"');
    out.extend_from_slice(prefix.as_bytes());
    for &b in path {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b if special(b) => out.extend_from_slice(format!("\\{b:03o}").as_bytes()),
            b => out.push(b),
        }
    }
    out.push(b'"');
    out
}

fn line(out: &mut Vec<u8>, parts: &[&[u8]]) {
    for p in parts {
        out.extend_from_slice(p);
    }
    out.push(b'\n');
}

/// A new file holding only the selected lines.
fn create_patch(diff: &FileDiff, path: &[u8], mode: u32, kind: LineKind, sel: &[bool]) -> Vec<u8> {
    let (a, b) = (header_path("a/", path), header_path("b/", path));
    let mut out = Vec::new();
    line(&mut out, &[b"diff --git ", &a, b" ", &b]);
    line(&mut out, &[format!("new file mode {mode:o}").as_bytes()]);
    line(&mut out, &[b"--- /dev/null"]);
    line(&mut out, &[b"+++ ", &b]);
    let mut body = Vec::new();
    let mut n = 0usize;
    let mut last_emitted = false;
    for (i, l) in diff.lines.iter().enumerate() {
        match l.kind {
            // "\ No newline at end of file" belongs to the line before it
            LineKind::Meta => {
                if last_emitted {
                    line(&mut body, &[b"\\ No newline at end of file"]);
                }
                continue;
            }
            k if k == kind && sel[i] => {
                line(&mut body, &[b"+", &l.raw]);
                n += 1;
                last_emitted = true;
            }
            _ => last_emitted = false,
        }
    }
    line(&mut out, &[format!("@@ -0,0 +1,{n} @@").as_bytes()]);
    out.extend_from_slice(&body);
    out
}

/// The whole file minus the selected lines (unselected ones are context).
fn remove_patch(diff: &FileDiff, path: &[u8], kind: LineKind, sel: &[bool]) -> Vec<u8> {
    let (a, b) = (header_path("a/", path), header_path("b/", path));
    let mut out = Vec::new();
    line(&mut out, &[b"diff --git ", &a, b" ", &b]);
    line(&mut out, &[b"--- ", &a]);
    line(&mut out, &[b"+++ ", &b]);
    let mut body = Vec::new();
    let (mut old_n, mut new_n) = (0usize, 0usize);
    let mut last_emitted = false;
    for (i, l) in diff.lines.iter().enumerate() {
        match l.kind {
            LineKind::Meta => {
                if last_emitted {
                    line(&mut body, &[b"\\ No newline at end of file"]);
                }
                continue;
            }
            k if k == kind => {
                old_n += 1;
                if sel[i] {
                    line(&mut body, &[b"-", &l.raw]);
                } else {
                    new_n += 1;
                    line(&mut body, &[b" ", &l.raw]);
                }
                last_emitted = true;
            }
            _ => last_emitted = false,
        }
    }
    line(
        &mut out,
        &[format!("@@ -1,{old_n} +1,{new_n} @@").as_bytes()],
    );
    out.extend_from_slice(&body);
    out
}

/// The UI action for staging / unstaging / discarding `lines` (or, with `None`, all lines) of
/// the given hunks of a new / deleted file. Discards ask first.
pub fn action(
    tab: &RepoTab,
    diff: &FileDiff,
    hunks: &[usize],
    lines: Option<&std::collections::BTreeSet<usize>>,
    act: Act,
) -> Option<Action> {
    let path = match tab.diff_target.as_ref()? {
        DiffTarget::Staged { path } | DiffTarget::Unstaged { path } => path.clone(),
        DiffTarget::Commit { .. } => return None,
    };
    let plan = match lines {
        Some(sel) => plan(diff, hunks, &|i| sel.contains(&i), act)?,
        None => plan(diff, hunks, &|_| true, act)?,
    };
    let what = match lines {
        Some(sel) => format!("{} line(s)", sel.len()),
        None => "hunk".into(),
    };
    match plan {
        Plan::Whole => Some(match act {
            Act::Stage => Action::Run(Op::Stage(vec![path])),
            Act::Unstage => Action::Run(Op::Unstage {
                paths: vec![path],
                unborn: tab.repo.is_head_unborn(),
            }),
            Act::Discard => {
                let f = tab.status.unstaged.iter().find(|f| f.path == path)?;
                let (t, u) = crate::views::split_tracked(std::slice::from_ref(f));
                Action::Dialog(crate::views::discard_dialog(f, t, u))
            }
        }),
        Plan::Apply { patch, cached } => {
            let label = match act {
                Act::Stage => format!("Stage {what}"),
                Act::Unstage => format!("Unstage {what}"),
                Act::Discard => format!("Discard {what}"),
            };
            let op = Op::ApplyPatch {
                patch,
                cached,
                reverse: false,
                zero_context: false,
                label: label.clone(),
            };
            Some(match act {
                Act::Discard => Action::Dialog(Dialog::Confirm {
                    title: "Discard changes".into(),
                    text: format!("{label} from the working copy?\nThis cannot be undone."),
                    op,
                    danger: true,
                }),
                _ => Action::Run(op),
            })
        }
    }
}

/// Same diff target and the same lines before and after a refresh (so picked lines still
/// point at the same text).
pub fn unchanged(
    t0: &Option<DiffTarget>,
    d0: &Option<Result<FileDiff, String>>,
    t1: &Option<DiffTarget>,
    d1: &Option<Result<FileDiff, String>>,
) -> bool {
    match (d0, d1) {
        (Some(Ok(a)), Some(Ok(b))) => {
            t0 == t1
                && a.lines.len() == b.lines.len()
                && a.lines
                    .iter()
                    .zip(&b.lines)
                    .all(|(x, y)| x.kind == y.kind && x.raw == y.raw)
        }
        _ => false,
    }
}

/// Dev only (`FOXGIT_DEMO`): `diff:<path>` / `staged:<path>` show that working-copy diff in
/// Changes, `lines:<from>-<to>` selects its changed lines (diff line indices, inclusive),
/// `commit:<rev>` selects a commit in History and `cdiff:<path>` one of its files, `light`
/// switches to the light theme for this run. Returns false for keys it doesn't know.
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, ctx: &eframe::egui::Context, k: &str, arg: &str) -> bool {
    match k {
        "light" => crate::theme::apply(ctx, false),
        "diff" | "staged" => {
            tab.view = crate::app::View::FileStatus;
            let path = arg.to_string();
            tab.select_diff(if k == "staged" {
                DiffTarget::Staged { path }
            } else {
                DiffTarget::Unstaged { path }
            });
        }
        "commit" => {
            let oid = tab.repo.repo.revparse_single(arg).map(|o| o.id());
            if let Ok(oid) = oid {
                tab.view = crate::app::View::History;
                tab.select_commit(oid);
            }
        }
        "cdiff" => {
            if let Some(oid) = tab.selected_commit {
                tab.select_diff(DiffTarget::Commit {
                    oid,
                    path: arg.to_string(),
                });
            }
        }
        "lines" => {
            let (a, b) = arg.split_once('-').unwrap_or((arg, arg));
            let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) else {
                return true;
            };
            if let Some(Ok(d)) = &tab.diff {
                let changed: Vec<usize> = (a..=b)
                    .filter(|&i| {
                        d.lines
                            .get(i)
                            .is_some_and(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))
                    })
                    .collect();
                tab.line_sel.extend(changed);
            }
        }
        _ => {
            return crate::filetree::demo(k)
                || crate::imagediff::demo(ctx, k, arg)
                || crate::preview::demo(ctx, k)
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{DiffLine, Hunk};

    fn diff(
        kind: LineKind,
        lines: &[&[u8]],
        no_final_newline: bool,
        delta: ChangeKind,
    ) -> FileDiff {
        let mut fd = FileDiff {
            old_path: b"dir/f x.txt".to_vec(),
            new_path: b"dir/f x.txt".to_vec(),
            delta: Some(delta),
            modes: match delta {
                ChangeKind::Deleted => (0o100644, 0),
                _ => (0, 0o100755),
            },
            ..Default::default()
        };
        fd.lines.push(DiffLine {
            kind: LineKind::Hunk,
            old_no: None,
            new_no: None,
            text: String::new(),
            raw: Vec::new(),
        });
        for l in lines {
            fd.lines.push(DiffLine {
                kind,
                old_no: None,
                new_no: None,
                text: String::from_utf8_lossy(l).into(),
                raw: l.to_vec(),
            });
        }
        if no_final_newline {
            fd.lines.push(DiffLine {
                kind: LineKind::Meta,
                old_no: None,
                new_no: None,
                text: "\\ No newline at end of file".into(),
                raw: Vec::new(),
            });
        }
        fd.hunks.push(Hunk {
            header: 0,
            end: fd.lines.len(),
            old_start: 0,
            new_start: 1,
        });
        fd
    }

    fn apply(p: Option<Plan>) -> (String, bool) {
        match p {
            Some(Plan::Apply { patch, cached }) => (String::from_utf8_lossy(&patch).into(), cached),
            other => panic!("expected a patch, got {other:?}"),
        }
    }

    #[test]
    fn shapes() {
        let new = diff(LineKind::Added, &[b"a"], false, ChangeKind::Untracked);
        assert_eq!(shape(&new), Some(Shape::New));
        let del = diff(LineKind::Removed, &[b"a"], false, ChangeKind::Deleted);
        assert_eq!(shape(&del), Some(Shape::Deleted));
        let modified = diff(LineKind::Added, &[b"a"], false, ChangeKind::Modified);
        assert_eq!(shape(&modified), None);
        let mut link = new.clone();
        link.modes.1 = 0o120000;
        assert_eq!(shape(&link), None, "symlinks stay whole-file");
        let mut bin = new.clone();
        bin.binary = true;
        assert_eq!(shape(&bin), None);
        let conflicted = diff(LineKind::Added, &[b"a"], false, ChangeKind::Conflicted);
        assert_eq!(shape(&conflicted), None);
    }

    #[test]
    fn stage_lines_of_a_new_file_creates_it_with_only_those() {
        let d = diff(
            LineKind::Added,
            &[b"one\r", b"two\r", b"three"],
            true,
            ChangeKind::Untracked,
        );
        // lines 1 and 3 (indices into `lines`; 0 is the hunk header)
        let (p, cached) = apply(plan(&d, &[0], &|i| i == 1 || i == 3, Act::Stage));
        assert!(cached);
        assert_eq!(
            p,
            "diff --git a/dir/f x.txt b/dir/f x.txt\nnew file mode 100755\n--- /dev/null\n\
             +++ b/dir/f x.txt\n@@ -0,0 +1,2 @@\n+one\r\n+three\n\\ No newline at end of file\n"
        );
        // without the last line the post-image ends with a newline (no marker)
        let (p, _) = apply(plan(&d, &[0], &|i| i == 2, Act::Stage));
        assert!(p.ends_with("@@ -0,0 +1,1 @@\n+two\r\n"), "{p}");
    }

    #[test]
    fn unstage_or_discard_lines_of_a_new_file_removes_them() {
        let d = diff(
            LineKind::Added,
            &[b"a", b"b", b"c"],
            true,
            ChangeKind::Added,
        );
        let (p, cached) = apply(plan(&d, &[0], &|i| i == 3, Act::Unstage));
        assert!(cached);
        assert!(
            p.ends_with("--- a/dir/f x.txt\n+++ b/dir/f x.txt\n@@ -1,3 +1,2 @@\n a\n b\n-c\n\\ No newline at end of file\n"),
            "{p}"
        );
        let (_, cached) = apply(plan(&d, &[0], &|i| i == 1, Act::Discard));
        assert!(!cached, "discard works on the working copy");
    }

    #[test]
    fn deleted_files_stage_removes_and_unstage_creates() {
        let d = diff(LineKind::Removed, &[b"x", b"y"], false, ChangeKind::Deleted);
        let (p, cached) = apply(plan(&d, &[0], &|i| i == 1, Act::Stage));
        assert!(cached);
        assert!(p.ends_with("@@ -1,2 +1,1 @@\n-x\n y\n"), "{p}");
        let (p, cached) = apply(plan(&d, &[0], &|i| i == 2, Act::Discard));
        assert!(!cached);
        assert!(
            p.contains("new file mode 100644\n--- /dev/null\n") && p.ends_with("+1,1 @@\n+y\n"),
            "{p}"
        );
        let (p, _) = apply(plan(&d, &[0], &|i| i == 2, Act::Unstage));
        assert!(p.contains("new file mode"), "{p}");
    }

    #[test]
    fn everything_or_nothing_selected() {
        let d = diff(LineKind::Added, &[b"a", b"b"], false, ChangeKind::Untracked);
        assert_eq!(plan(&d, &[0], &|_| true, Act::Stage), Some(Plan::Whole));
        assert_eq!(plan(&d, &[0], &|_| false, Act::Stage), None);
        // the hunk header / out-of-range hunks don't count
        assert_eq!(plan(&d, &[0], &|i| i == 0, Act::Stage), None);
        assert_eq!(plan(&d, &[7], &|_| true, Act::Stage), None);
    }

    #[test]
    fn refresh_keeps_the_selection_only_when_nothing_changed() {
        let t = Some(DiffTarget::Unstaged { path: "f".into() });
        let a = Some(Ok(diff(
            LineKind::Added,
            &[b"a", b"b"],
            false,
            ChangeKind::Untracked,
        )));
        let b = Some(Ok(diff(
            LineKind::Added,
            &[b"a", b"c"],
            false,
            ChangeKind::Untracked,
        )));
        assert!(unchanged(&t, &a, &t, &a.clone()));
        assert!(!unchanged(&t, &a, &t, &b));
        let other = Some(DiffTarget::Staged { path: "f".into() });
        assert!(!unchanged(&t, &a, &other, &a.clone()));
        assert!(!unchanged(&t, &None, &t, &a));
    }

    #[test]
    fn special_paths_are_quoted() {
        assert_eq!(
            header_path("a/", "ไทย x.txt".as_bytes()),
            "a/ไทย x.txt".as_bytes()
        );
        assert_eq!(
            header_path("b/", b"say \"hi\".txt"),
            b"\"b/say \\\"hi\\\".txt\""
        );
        assert_eq!(header_path("a/", b"t\tab"), b"\"a/t\\tab\"");
        assert_eq!(header_path("a/", b"x\x01"), b"\"a/x\\001\"");
    }
}
