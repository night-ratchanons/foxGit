//! A file as it was in a commit: restore it to the working copy (`Op::RestoreFile` =
//! `git restore --source=<sha> --worktree`), restore the version before the commit, save it
//! somewhere else, or open it in the editor. Used by the History commit file list (right-click),
//! the file-history window, Compare and Browse.

use crate::app::{Action, Dialog};
use crate::git::Op;
use eframe::egui;
use git2::{Oid, Repository};
use std::path::{Path, PathBuf};

/// What the Compare / Browse / file-history windows ask the app to do. The windows belong to a
/// repository that may not be the active tab, so every request names it.
pub enum Out {
    /// Act on a file of `repo` (restore, or just tell the user how it went).
    File(PathBuf, Req),
    /// Open the file-history (or blame) window, at `rev` (None = HEAD).
    History {
        repo: PathBuf,
        path: String,
        blame: bool,
        rev: Option<Oid>,
    },
    /// Open the Browse window at a commit.
    Browse { repo: PathBuf, rev: Oid },
    /// Select a commit in the repository's History.
    ShowCommit { repo: PathBuf, oid: Oid },
}

/// Result of a file action.
pub enum Req {
    /// Restore a file from a commit; ask first when `dirty` (it overwrites uncommitted work).
    Restore {
        op: Op,
        path: String,
        /// Short SHA (or `abc1234^`) the version comes from.
        from: String,
        dirty: bool,
    },
    Notify(String, bool),
}

fn short(oid: Oid) -> String {
    oid.to_string()[..7].to_string()
}

/// Bytes of `path` in commit `rev` (raw blob: no eol / LFS smudging).
pub fn blob_at(repo: &Repository, rev: Oid, path: &str) -> Result<Vec<u8>, String> {
    let tree = repo
        .find_commit(rev)
        .and_then(|c| c.tree())
        .map_err(|e| e.message().to_string())?;
    let entry = tree
        .get_path(Path::new(path))
        .map_err(|_| format!("{path} isn't in {}", short(rev)))?;
    let blob = repo
        .find_blob(entry.id())
        .map_err(|_| format!("{path} isn't a file in {}", short(rev)))?;
    Ok(blob.content().to_vec())
}

/// Does commit `rev` have a file (blob) at `path`?
pub fn exists_at(repo: &Repository, rev: Oid, path: &str) -> bool {
    repo.find_commit(rev)
        .and_then(|c| c.tree())
        .ok()
        .and_then(|t| t.get_path(Path::new(path)).ok())
        .is_some_and(|e| e.kind() == Some(git2::ObjectType::Blob))
}

/// Would restoring `path` overwrite something not committed (changed, staged, deleted,
/// untracked or ignored file in the working copy)?
pub fn is_dirty(repo: &Repository, path: &str) -> bool {
    match repo.status_file(Path::new(path)) {
        Ok(s) => !s.is_empty(),
        Err(_) => repo
            .workdir()
            .is_some_and(|w| w.join(path).symlink_metadata().is_ok()),
    }
}

/// Restore `path` from `source` (`label` = how it shows, e.g. `abc1234` or `abc1234^`).
pub fn restore_req(repo: &Repository, source: Oid, label: String, path: &str) -> Req {
    Req::Restore {
        op: Op::RestoreFile {
            source: source.to_string(),
            path: path.to_string(),
        },
        path: path.to_string(),
        from: label,
        dirty: is_dirty(repo, path),
    }
}

/// "Overwrite your changes?" for a restore over uncommitted work.
pub fn confirm_dialog(op: Op, path: &str, from: &str) -> Dialog {
    Dialog::Confirm {
        title: "Overwrite your changes?".into(),
        text: format!(
            "{path} has uncommitted changes.\n\nRestoring the version from {from} replaces the \
             file in the working copy — those changes are lost. Staged changes stay staged."
        ),
        op,
        danger: true,
    }
}

/// For views on the active tab: the request as an app action.
pub fn to_action(r: Req) -> Action {
    match r {
        Req::Restore {
            op,
            path,
            from,
            dirty,
        } => {
            if dirty {
                Action::Dialog(confirm_dialog(op, &path, &from))
            } else {
                Action::Run(op)
            }
        }
        Req::Notify(text, ok) => Action::Notify(text, ok),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// "Save as…" dialog, then write the bytes of `path` at `rev`. `None` = cancelled.
pub fn save_as(repo: &Repository, rev: Oid, path: &str) -> Option<Req> {
    let bytes = match blob_at(repo, rev, path) {
        Ok(b) => b,
        Err(e) => return Some(Req::Notify(e, false)),
    };
    let dest = rfd::FileDialog::new()
        .set_title(format!(
            "Save {} as it was in {}",
            file_name(path),
            short(rev)
        ))
        .set_file_name(file_name(path))
        .save_file()?;
    Some(match std::fs::write(&dest, bytes) {
        Ok(()) => Req::Notify(
            format!(
                "Saved {} ({}) to {}",
                file_name(path),
                short(rev),
                dest.display()
            ),
            true,
        ),
        Err(e) => Req::Notify(format!("Could not save {}: {e}", dest.display()), false),
    })
}

/// Write `path` at `rev` to a read-only temp file `<tmp>/foxgit-versions/<sha>/<name>`.
pub fn temp_copy(repo: &Repository, rev: Oid, path: &str) -> Result<PathBuf, String> {
    let bytes = blob_at(repo, rev, path)?;
    let dir = std::env::temp_dir()
        .join("foxgit-versions")
        .join(short(rev));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(file_name(path));
    // an older copy is read-only: replace it
    let _ = std::fs::remove_file(&dest);
    std::fs::write(&dest, bytes).map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
    if let Ok(meta) = std::fs::metadata(&dest) {
        let mut perm = meta.permissions();
        perm.set_readonly(true);
        let _ = std::fs::set_permissions(&dest, perm);
    }
    Ok(dest)
}

/// Open `path` at `rev` (as a temp copy): text in the code editor, other files with the
/// system's default app.
pub fn open_version(repo: &Repository, rev: Oid, path: &str) -> Req {
    let dest = match temp_copy(repo, rev, path) {
        Ok(d) => d,
        Err(e) => return Req::Notify(e, false),
    };
    let text = blob_at(repo, rev, path).is_ok_and(|b| !b.contains(&0));
    let r = match (text, repo.workdir()) {
        (true, Some(work)) => crate::desktop::open_in_editor(work, Some(&dest), None),
        _ => crate::desktop::open_with_system(&dest).map(|_| "the default app".to_string()),
    };
    match r {
        Ok(app) => Req::Notify(
            format!(
                "Opened {} as it was in {} in {app}",
                file_name(path),
                short(rev)
            ),
            true,
        ),
        Err(e) => Req::Notify(e, false),
    }
}

/// The right-click menu of a file in a commit: restore this version / the one before, save
/// or open it. `renamed_to` = the file has another name now (file history of a renamed file):
/// restoring would bring back the old name, so it is offered as Save / Open only.
pub fn file_menu(
    ui: &mut egui::Ui,
    repo: &Repository,
    rev: Oid,
    path: &str,
    renamed_to: Option<&str>,
) -> Option<Req> {
    let commit = repo.find_commit(rev).ok()?;
    let parent = commit.parent_id(0).ok();
    let merge = commit.parent_count() > 1;
    let here = exists_at(repo, rev, path);
    let before = parent.filter(|p| exists_at(repo, *p, path));
    let mut out = None;

    let renamed_tip = renamed_to.map(|now| {
        format!("This version was called {path} (it's {now} now) — Save or Open it instead")
    });
    let r = ui
        .add_enabled(
            here && renamed_to.is_none(),
            egui::Button::new("Restore this version to working copy"),
        )
        .on_hover_text(format!(
            "git restore --source={} --worktree — the file becomes this commit's version (not staged)",
            short(rev)
        ));
    let r = match (&renamed_tip, here) {
        (Some(t), _) => r.on_disabled_hover_text(t),
        (None, false) => r.on_disabled_hover_text("This commit deletes the file"),
        _ => r,
    };
    if r.clicked() {
        out = Some(restore_req(repo, rev, short(rev), path));
        ui.close();
    }
    let r = ui
        .add_enabled(
            before.is_some() && renamed_to.is_none(),
            egui::Button::new("Restore version before this commit"),
        )
        .on_hover_text(if merge {
            "The file as it was in the merge's first parent"
        } else {
            "The file as it was just before this commit — undoes this commit's change to it"
        });
    let r = match (&renamed_tip, parent) {
        (Some(t), _) => r.on_disabled_hover_text(t),
        (None, None) => r.on_disabled_hover_text("This is the first commit — nothing before it"),
        (None, Some(_)) => r.on_disabled_hover_text(
            "The file didn't exist before this commit (added or renamed here)",
        ),
    };
    if r.clicked() {
        if let Some(p) = before {
            out = Some(restore_req(repo, p, format!("{}^", short(rev)), path));
        }
        ui.close();
    }
    ui.separator();
    // a deleted file: its last version is the one before the commit
    let (src, what) = if here {
        (Some(rev), "this version")
    } else {
        (before, "version before this commit")
    };
    if ui
        .add_enabled(src.is_some(), egui::Button::new(format!("Save {what} as…")))
        .clicked()
    {
        ui.close();
        if let Some(s) = src {
            out = save_as(repo, s, path);
        }
    }
    if ui
        .add_enabled(src.is_some(), egui::Button::new(format!("Open {what}")))
        .on_hover_text("A read-only copy in a temporary folder, in your code editor")
        .clicked()
    {
        ui.close();
        if let Some(s) = src {
            out = Some(open_version(repo, s, path));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::run_git;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
        out.text
    }

    /// Thai name with spaces and glob characters, changed then deleted.
    const NAME: &str = "เอกสาร/ไฟล์ ทดสอบ [1].txt";

    fn setup() -> (tempfile::TempDir, Vec<Oid>) {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        git(d, &["config", "core.autocrlf", "false"]);
        fs::create_dir_all(d.join("เอกสาร")).unwrap();
        fs::write(d.join(NAME), "one\r\n").unwrap();
        // a file the glob `[1]` would match if the pathspec weren't literal
        fs::write(d.join("เอกสาร/ไฟล์ ทดสอบ 1.txt"), "other\n").unwrap();
        fs::write(d.join("a.txt"), "a1\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        fs::write(d.join(NAME), "two\r\n").unwrap();
        fs::write(d.join("a.txt"), "a2\n").unwrap();
        git(d, &["commit", "-q", "-am", "second"]);
        git(d, &["--literal-pathspecs", "rm", "-q", "--", NAME]);
        git(d, &["commit", "-q", "-m", "delete"]);
        let repo = Repository::open(d).unwrap();
        let mut oids = Vec::new();
        let mut c = repo.head().unwrap().peel_to_commit().unwrap();
        loop {
            oids.push(c.id());
            match c.parent(0) {
                Ok(p) => c = p,
                Err(_) => break,
            }
        }
        oids.reverse(); // first, second, delete
        (t, oids)
    }

    #[test]
    fn restore_file_op_brings_back_old_and_deleted_versions() {
        let (t, o) = setup();
        let d = t.path();
        let repo = Repository::open(d).unwrap();
        assert!(exists_at(&repo, o[1], NAME));
        assert!(!exists_at(&repo, o[2], NAME));
        assert_eq!(blob_at(&repo, o[0], NAME).unwrap(), b"one\r\n");
        assert!(blob_at(&repo, o[2], NAME).is_err());

        // a file deleted by the last commit: the version before it comes back, untracked
        let op = Op::RestoreFile {
            source: o[1].to_string(),
            path: NAME.into(),
        };
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(fs::read(d.join(NAME)).unwrap(), b"two\r\n");
        assert!(is_dirty(&repo, NAME));
        // the glob twin is untouched
        assert_eq!(
            fs::read(d.join("เอกสาร/ไฟล์ ทดสอบ 1.txt")).unwrap(),
            b"other\n"
        );

        // an older version over a clean tracked file: working copy only, index untouched
        assert!(!is_dirty(&repo, "a.txt"));
        let out = Op::RestoreFile {
            source: o[0].to_string(),
            path: "a.txt".into(),
        }
        .run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"a1\n");
        assert!(is_dirty(&repo, "a.txt"));
        let staged = git(d, &["diff", "--cached", "--name-only"]);
        assert!(staged.trim().is_empty(), "nothing staged: {staged}");

        // a version that doesn't have the file fails instead of deleting anything
        let out = Op::RestoreFile {
            source: o[2].to_string(),
            path: NAME.into(),
        }
        .run(d);
        assert!(!out.ok);
        assert!(d.join(NAME).exists());
    }

    #[test]
    fn temp_copy_writes_the_old_bytes() {
        let (t, o) = setup();
        let repo = Repository::open(t.path()).unwrap();
        let p = temp_copy(&repo, o[0], NAME).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"one\r\n");
        assert!(p.ends_with("ไฟล์ ทดสอบ [1].txt"));
        // again (the old copy is read-only)
        let p2 = temp_copy(&repo, o[0], NAME).unwrap();
        assert_eq!(p, p2);
        assert!(temp_copy(&repo, o[2], NAME).is_err());
    }

    #[test]
    fn restore_req_asks_first_only_over_uncommitted_work() {
        let (t, o) = setup();
        let d = t.path();
        let repo = Repository::open(d).unwrap();
        let clean = restore_req(&repo, o[0], "x".into(), "a.txt");
        assert!(matches!(clean, Req::Restore { dirty: false, .. }));
        assert!(matches!(
            to_action(clean),
            Action::Run(Op::RestoreFile { .. })
        ));
        fs::write(d.join("a.txt"), "mine\n").unwrap();
        let dirty = restore_req(&repo, o[0], "x".into(), "a.txt");
        assert!(matches!(dirty, Req::Restore { dirty: true, .. }));
        assert!(matches!(
            to_action(dirty),
            Action::Dialog(Dialog::Confirm { danger: true, .. })
        ));
        // an untracked file in the way counts too
        fs::write(d.join("new.txt"), "x\n").unwrap();
        assert!(is_dirty(&repo, "new.txt"));
        assert!(!is_dirty(&repo, "nothing-here.txt"));
    }
}
