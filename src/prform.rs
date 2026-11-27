//! What GitHub's "Open a pull request" page shows, computed locally: the repository's PR
//! templates, the commits and files between base and head, whether they merge cleanly, and the
//! title / description GitHub would suggest.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct CommitLine {
    pub short: String,
    pub subject: String,
    pub body: String,
    pub author: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileLine {
    pub path: String,
    pub status: char,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Compare {
    /// Newest first.
    pub commits: Vec<CommitLine>,
    pub files: Vec<FileLine>,
    /// `Some(false)`: merging would conflict.
    pub mergeable: Option<bool>,
}

/// Pull request templates GitHub would offer: `(name, text)`.
pub fn templates(workdir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for dir in [".github", "", "docs"] {
        let d = workdir.join(dir);
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if (lower == "pull_request_template.md" || lower == "pull_request_template")
                && e.path().is_file()
            {
                if let Ok(t) = std::fs::read_to_string(e.path()) {
                    out.push(("Default".to_string(), t));
                }
            }
        }
        // several templates: .github/PULL_REQUEST_TEMPLATE/*.md
        for sub in ["PULL_REQUEST_TEMPLATE", "pull_request_template"] {
            let Ok(rd) = std::fs::read_dir(d.join(sub)) else {
                continue;
            };
            let mut many: Vec<(String, String)> = rd
                .flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("md"))
                })
                .filter_map(|e| {
                    let name = e
                        .path()
                        .file_stem()?
                        .to_string_lossy()
                        .replace(['_', '-'], " ");
                    Some((name, std::fs::read_to_string(e.path()).ok()?))
                })
                .collect();
            many.sort();
            out.extend(many);
        }
    }
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

fn resolve<'r>(repo: &'r git2::Repository, names: &[String]) -> Option<git2::Commit<'r>> {
    names
        .iter()
        .find_map(|n| repo.revparse_single(n).ok()?.peel_to_commit().ok())
}

/// Commits and files of `head` that `base` doesn't have, and a trial merge.
/// `head` / `base` are tried in order (e.g. the local branch, then the remote one).
pub fn compare(repo_path: &Path, base: &[String], head: &[String]) -> Result<Compare, String> {
    let repo = git2::Repository::open(repo_path).map_err(|e| e.message().to_string())?;
    let b = resolve(&repo, base).ok_or_else(|| format!("can't find {}", base.join(" / ")))?;
    let h = resolve(&repo, head).ok_or_else(|| format!("can't find {}", head.join(" / ")))?;
    let mb = repo
        .merge_base(h.id(), b.id())
        .map_err(|_| "these branches have no common history".to_string())?;

    let mut walk = repo.revwalk().map_err(|e| e.message().to_string())?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .ok();
    walk.push(h.id()).map_err(|e| e.message().to_string())?;
    walk.hide(b.id()).map_err(|e| e.message().to_string())?;
    let mut commits = Vec::new();
    for oid in walk.flatten().take(250) {
        let Ok(c) = repo.find_commit(oid) else {
            continue;
        };
        let msg = String::from_utf8_lossy(c.message_bytes()).to_string();
        let (subject, body) = match msg.split_once('\n') {
            Some((s, b)) => (s.trim().to_string(), b.trim().to_string()),
            None => (msg.trim().to_string(), String::new()),
        };
        commits.push(CommitLine {
            short: oid.to_string()[..7].to_string(),
            subject,
            body,
            author: String::from_utf8_lossy(c.author().name_bytes()).to_string(),
        });
    }

    let old = repo
        .find_commit(mb)
        .and_then(|c| c.tree())
        .map_err(|e| e.message().to_string())?;
    let new = h.tree().map_err(|e| e.message().to_string())?;
    let mut diff = repo
        .diff_tree_to_tree(Some(&old), Some(&new), None)
        .map_err(|e| e.message().to_string())?;
    let mut f = git2::DiffFindOptions::new();
    f.renames(true);
    let _ = diff.find_similar(Some(&mut f));
    let mut files = Vec::new();
    for (i, d) in diff.deltas().enumerate() {
        let path = d
            .new_file()
            .path()
            .or(d.old_file().path())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let status = match d.status() {
            git2::Delta::Added => 'A',
            git2::Delta::Deleted => 'D',
            git2::Delta::Renamed => 'R',
            _ => 'M',
        };
        let (added, removed) = git2::Patch::from_diff(&diff, i)
            .ok()
            .flatten()
            .and_then(|p| p.line_stats().ok())
            .map(|(_, a, r)| (a, r))
            .unwrap_or((0, 0));
        files.push(FileLine {
            path,
            status,
            added,
            removed,
        });
    }

    let mergeable = repo
        .merge_commits(&b, &h, None)
        .ok()
        .map(|idx| !idx.has_conflicts());
    Ok(Compare {
        commits,
        files,
        mergeable,
    })
}

/// Title and description GitHub suggests: one commit → its subject and body (then the
/// template, if any); several commits → the branch name and the template (or nothing).
pub fn suggest(c: &Compare, branch_title: &str, template: Option<&str>) -> (String, String) {
    match c.commits.as_slice() {
        [one] => {
            let body = match template {
                Some(t) if one.body.is_empty() => t.to_string(),
                Some(t) => format!("{}\n\n{t}", one.body),
                None => one.body.clone(),
            };
            (one.subject.clone(), body)
        }
        _ => (
            branch_title.to_string(),
            template.unwrap_or_default().to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn git(d: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Mali")
            .env("GIT_AUTHOR_EMAIL", "m@example.com")
            .env("GIT_COMMITTER_NAME", "Mali")
            .env("GIT_COMMITTER_EMAIL", "m@example.com")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn compares_branches_and_spots_conflicts() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        fs::write(d.join("a.txt"), "one\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        fs::write(d.join("b.txt"), "new\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "Add b\n\nBecause we need it."]);
        let c = compare(d, &["main".into()], &["feature".into()]).unwrap();
        assert_eq!(c.commits.len(), 1);
        assert_eq!(c.commits[0].subject, "Add b");
        assert_eq!(
            c.files,
            [FileLine {
                path: "b.txt".into(),
                status: 'A',
                added: 1,
                removed: 0
            }]
        );
        assert_eq!(c.mergeable, Some(true));
        assert_eq!(
            suggest(&c, "Feature", None),
            ("Add b".into(), "Because we need it.".into())
        );
        assert_eq!(
            suggest(&c, "Feature", Some("## Checklist")).1,
            "Because we need it.\n\n## Checklist"
        );

        // both sides edit a.txt: conflict
        fs::write(d.join("a.txt"), "feature\n").unwrap();
        git(d, &["commit", "-q", "-am", "Edit a on feature"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "main\n").unwrap();
        git(d, &["commit", "-q", "-am", "Edit a on main"]);
        let c = compare(
            d,
            &["origin/main".into(), "main".into()],
            &["feature".into()],
        )
        .unwrap();
        assert_eq!(c.mergeable, Some(false));
        assert_eq!(c.commits.len(), 2);
        let (title, body) = suggest(&c, "Feature", None);
        assert_eq!(title, "Feature");
        assert_eq!(body, "");
        assert_eq!(suggest(&c, "Feature", Some("## T")).1, "## T");
    }

    #[test]
    fn finds_templates() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(templates(d).is_empty());
        fs::create_dir_all(d.join(".github/PULL_REQUEST_TEMPLATE")).unwrap();
        fs::write(d.join(".github/pull_request_template.md"), "## What\n").unwrap();
        fs::write(
            d.join(".github/PULL_REQUEST_TEMPLATE/bug_fix.md"),
            "## Bug\n",
        )
        .unwrap();
        let got = templates(d);
        assert_eq!(got[0], ("Default".into(), "## What\n".into()));
        assert_eq!(got[1], ("bug fix".into(), "## Bug\n".into()));
    }
}
