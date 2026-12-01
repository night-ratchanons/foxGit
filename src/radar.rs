//! Conflict radar (Changes view): files you're changing — the working copy plus the commits of
//! your branch since it left the remote's default branch — that open pull requests change too,
//! so you hear about a coming conflict before it happens.

use crate::github::PrFiles;
use std::collections::{BTreeMap, BTreeSet};

/// One of your files and the open pull requests that also change it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    /// (number, title, author)
    pub prs: Vec<(u64, String, String)>,
}

pub fn overlap(local: &BTreeSet<String>, prs: &[PrFiles]) -> Vec<Hit> {
    let mut by_path: BTreeMap<&str, Vec<(u64, String, String)>> = BTreeMap::new();
    for pr in prs {
        for f in &pr.files {
            if local.contains(f) {
                by_path.entry(f).or_default().push((
                    pr.number,
                    pr.title.clone(),
                    pr.author.clone(),
                ));
            }
        }
    }
    by_path
        .into_iter()
        .map(|(path, prs)| Hit {
            path: path.to_string(),
            prs,
        })
        .collect()
}

/// Files changed by the commits on HEAD that the remote's default branch doesn't have
/// (`remote/HEAD`, else `remote/main` / `remote/master`). libgit2 reads only.
pub fn branch_files(repo: &git2::Repository, remote: &str) -> Vec<String> {
    let base = [
        format!("refs/remotes/{remote}/HEAD"),
        format!("refs/remotes/{remote}/main"),
        format!("refs/remotes/{remote}/master"),
    ]
    .iter()
    .find_map(|r| repo.find_reference(r).ok()?.resolve().ok()?.target());
    let (Some(base), Ok(head)) = (base, repo.head().and_then(|h| h.peel_to_commit())) else {
        return Vec::new();
    };
    let Ok(mb) = repo.merge_base(base, head.id()) else {
        return Vec::new();
    };
    if mb == head.id() {
        return Vec::new();
    }
    let (Ok(a), Ok(b)) = (repo.find_commit(mb).and_then(|c| c.tree()), head.tree()) else {
        return Vec::new();
    };
    let Ok(diff) = repo.diff_tree_to_tree(Some(&a), Some(&b), None) else {
        return Vec::new();
    };
    diff.deltas()
        .filter_map(|d| {
            d.new_file()
                .path()
                .or(d.old_file().path())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_shared_files() {
        let pr = |n, files: &[&str]| PrFiles {
            number: n,
            title: format!("PR {n}"),
            author: "mali".into(),
            head: format!("b{n}"),
            files: files.iter().map(|s| s.to_string()).collect(),
        };
        let local: BTreeSet<String> = ["src/a.js", "src/b.js", "README.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let hits = overlap(
            &local,
            &[pr(1, &["src/a.js", "x"]), pr(2, &["src/a.js", "README.md"])],
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "README.md");
        assert_eq!(hits[1].path, "src/a.js");
        assert_eq!(
            hits[1].prs.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert!(overlap(&BTreeSet::new(), &[pr(3, &["a"])]).is_empty());
    }

    #[test]
    fn branch_files_since_the_default_branch() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(p)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .status()
                .unwrap()
                .success();
            assert!(ok, "{args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(p.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "a"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&["checkout", "-qb", "feature"]);
        std::fs::create_dir(p.join("src")).unwrap();
        std::fs::write(p.join("src/b.txt"), "b\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "b"]);
        let repo = git2::Repository::open(p).unwrap();
        assert_eq!(branch_files(&repo, "origin"), vec!["src/b.txt"]);
        assert!(branch_files(&repo, "upstream").is_empty(), "no such remote");
    }
}
