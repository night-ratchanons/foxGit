//! Clean up branches: local branches already merged into the default branch, whose upstream is
//! gone (deleted on the remote — usually a merged pull request, squash-merges included) or with
//! no commit for 90 days, and remote branches merged into the default branch. Pick, then one
//! `git branch -D` / `git push --delete`. The current branch, the default branch, protected
//! names, agent branches and branches checked out in a worktree are never offered.

use crate::git::Op;
use crate::theme;
use eframe::egui;
use egui::{RichText, Stroke};
use git2::{BranchType, Oid, Repository};
use std::collections::HashSet;

const STALE_DAYS: i64 = 90;

#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    Merged(String),
    Gone(String),
    Stale(i64),
}

impl Reason {
    fn text(&self) -> String {
        match self {
            Reason::Merged(into) => format!("merged into {into}"),
            Reason::Gone(up) => format!("{up} is gone"),
            Reason::Stale(days) => format!("no commits for {days} days"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub name: String,
    pub reasons: Vec<Reason>,
    pub subject: String,
    pub when: i64,
    pub pick: bool,
}

/// The default branch to compare with: `remote/HEAD`, else `remote/main` / `remote/master`, else
/// local `main` / `master` → (display name, tip).
fn default_tip(repo: &Repository, remote: Option<&str>) -> Option<(String, Oid)> {
    let mut cands = Vec::new();
    if let Some(r) = remote {
        if let Ok(res) = repo
            .find_reference(&format!("refs/remotes/{r}/HEAD"))
            .and_then(|h| h.resolve())
        {
            if let (Some(tip), Ok(name)) = (res.target(), res.shorthand()) {
                return Some((name.to_string(), tip));
            }
        }
        cands.push(format!("refs/remotes/{r}/main"));
        cands.push(format!("refs/remotes/{r}/master"));
    }
    cands.push("refs/heads/main".into());
    cands.push("refs/heads/master".into());
    cands.iter().find_map(|c| {
        let r = repo.find_reference(c).ok()?;
        Some((r.shorthand().ok()?.to_string(), r.target()?))
    })
}

fn merged(repo: &Repository, base: Oid, tip: Oid) -> bool {
    base == tip || repo.graph_descendant_of(base, tip).unwrap_or(false)
}

/// Branches checked out in a worktree (git refuses to delete them).
fn worktree_branches(repo: &Repository) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Ok(names) = repo.worktrees() {
        for n in names.iter().flatten().flatten() {
            let Ok(wt) = repo.find_worktree(n) else {
                continue;
            };
            if let Ok(r) = Repository::open_from_worktree(&wt) {
                if let Some(b) = r
                    .head()
                    .ok()
                    .and_then(|h| h.shorthand().ok().map(String::from))
                {
                    out.insert(b);
                }
            }
        }
    }
    out
}

fn kept(name: &str, keep: &[String]) -> bool {
    name.starts_with("agent/")
        || ["main", "master", "develop", "dev", "trunk"].contains(&name)
        || keep.iter().any(|k| crate::guard::branch_matches(k, name))
}

/// Local branches worth deleting, merged / gone first. `now` = unix seconds.
pub fn local_candidates(
    repo: &Repository,
    remote: Option<&str>,
    keep: &[String],
    now: i64,
) -> Vec<Candidate> {
    let base = default_tip(repo, remote);
    let busy = worktree_branches(repo);
    let cfg = repo.config().ok();
    let mut out = Vec::new();
    let Ok(branches) = repo.branches(Some(BranchType::Local)) else {
        return out;
    };
    for (b, _) in branches.flatten() {
        let Some(name) = b.name().ok().flatten().map(String::from) else {
            continue;
        };
        if b.is_head() || busy.contains(&name) || kept(&name, keep) {
            continue;
        }
        if base
            .as_ref()
            .is_some_and(|(n, _)| n.rsplit('/').next() == Some(name.as_str()))
        {
            continue;
        }
        let Some(tip) = b.get().target() else {
            continue;
        };
        let Ok(commit) = repo.find_commit(tip) else {
            continue;
        };
        let mut reasons = Vec::new();
        if let Some((into, base)) = &base {
            if merged(repo, *base, tip) {
                reasons.push(Reason::Merged(into.clone()));
            }
        }
        // configured upstream whose remote-tracking branch no longer exists
        if b.upstream().is_err() {
            let get = |k: &str| cfg.as_ref()?.get_string(&format!("branch.{name}.{k}")).ok();
            if let (Some(r), Some(m)) = (get("remote"), get("merge")) {
                let up = m.strip_prefix("refs/heads/").unwrap_or(&m).to_string();
                if r != "." && repo.find_remote(&r).is_ok() {
                    reasons.push(Reason::Gone(format!("{r}/{up}")));
                }
            }
        }
        let when = commit.time().seconds();
        let days = (now - when) / 86_400;
        if reasons.is_empty() && days >= STALE_DAYS {
            reasons.push(Reason::Stale(days));
        }
        if reasons.is_empty() {
            continue;
        }
        let pick = !matches!(reasons[..], [Reason::Stale(_)]);
        out.push(Candidate {
            name,
            subject: commit.summary().ok().flatten().unwrap_or("").to_string(),
            when,
            pick,
            reasons,
        });
    }
    out.sort_by(|a, b| b.pick.cmp(&a.pick).then(a.name.cmp(&b.name)));
    out
}

/// Branches of `remote` merged into its default branch (never picked by default).
pub fn remote_candidates(
    repo: &Repository,
    remote: &str,
    keep: &[String],
    now: i64,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    let Some((into, base)) = default_tip(repo, Some(remote)) else {
        return out;
    };
    let Ok(branches) = repo.branches(Some(BranchType::Remote)) else {
        return out;
    };
    let prefix = format!("{remote}/");
    let head = repo
        .head()
        .ok()
        .and_then(|h| h.shorthand().ok().map(String::from));
    for (b, _) in branches.flatten() {
        let Some(full) = b.name().ok().flatten().map(String::from) else {
            continue;
        };
        let Some(name) = full.strip_prefix(&prefix) else {
            continue;
        };
        if name == "HEAD" || full == into || kept(name, keep) || head.as_deref() == Some(name) {
            continue;
        }
        let Some(tip) = b.get().target() else {
            continue;
        };
        if !merged(repo, base, tip) {
            continue;
        }
        let Ok(commit) = repo.find_commit(tip) else {
            continue;
        };
        let _ = now;
        out.push(Candidate {
            name: name.to_string(),
            reasons: vec![Reason::Merged(into.clone())],
            subject: commit.summary().ok().flatten().unwrap_or("").to_string(),
            when: commit.time().seconds(),
            pick: false,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub struct Cleanup {
    pub repo: std::path::PathBuf,
    remote: Option<String>,
    locals: Vec<Candidate>,
    remotes: Vec<Candidate>,
}

impl Cleanup {
    pub fn open(
        path: &std::path::Path,
        remote: Option<String>,
        keep: &[String],
    ) -> Result<Self, String> {
        let repo = Repository::open(path).map_err(|e| e.message().to_string())?;
        let now = chrono::Utc::now().timestamp();
        Ok(Self {
            repo: path.to_path_buf(),
            locals: local_candidates(&repo, remote.as_deref(), keep, now),
            remotes: remote
                .as_deref()
                .map(|r| remote_candidates(&repo, r, keep, now))
                .unwrap_or_default(),
            remote,
        })
    }

    /// The window; `Some(ops)` when the user deleted, `Some(empty)` when closed.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Vec<Op>> {
        let p = theme::palette(ctx.global_style().visuals.dark_mode);
        let mut close = false;
        let mut go = false;
        egui::Modal::new(egui::Id::unique("branch_cleanup")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading("Clean up branches");
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Merged and gone branches are picked. Deleted local branches can be brought \
                     back from the reflog for a while.",
                )
                .small()
                .color(p.subtext),
            );
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    section(ui, "Local branches", &mut self.locals, p);
                    if let Some(r) = &self.remote {
                        if !self.remotes.is_empty() {
                            ui.add_space(10.0);
                            section(
                                ui,
                                &format!("On {r} (deletes them for everyone)"),
                                &mut self.remotes,
                                p,
                            );
                        }
                    }
                    if self.locals.is_empty() && self.remotes.is_empty() {
                        ui.label(RichText::new("Nothing to clean up — nice.").color(p.faint));
                    }
                });
            ui.add_space(12.0);
            let n_local = self.locals.iter().filter(|c| c.pick).count();
            let n_remote = self.remotes.iter().filter(|c| c.pick).count();
            ui.horizontal(|ui| {
                let label = match (n_local, n_remote) {
                    (0, 0) => "Delete".to_string(),
                    (l, 0) => format!("Delete {l} branch{}", if l == 1 { "" } else { "es" }),
                    (0, r) => format!("Delete {r} on {}", self.remote.as_deref().unwrap_or("")),
                    (l, r) => format!(
                        "Delete {l} + {r} on {}",
                        self.remote.as_deref().unwrap_or("")
                    ),
                };
                if ui
                    .add_enabled(
                        n_local + n_remote > 0,
                        egui::Button::new(
                            RichText::new(label).strong().color(egui::Color32::WHITE),
                        )
                        .fill(p.red)
                        .stroke(Stroke::NONE)
                        .min_size(egui::vec2(0.0, 28.0)),
                    )
                    .clicked()
                {
                    go = true;
                }
                if ui
                    .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
                    .clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            });
        });
        if go {
            let mut ops = Vec::new();
            let locals: Vec<String> = self
                .locals
                .iter()
                .filter(|c| c.pick)
                .map(|c| c.name.clone())
                .collect();
            if !locals.is_empty() {
                ops.push(Op::DeleteBranches(locals));
            }
            let remotes: Vec<String> = self
                .remotes
                .iter()
                .filter(|c| c.pick)
                .map(|c| c.name.clone())
                .collect();
            if let (Some(remote), false) = (&self.remote, remotes.is_empty()) {
                ops.push(Op::DeleteRemoteBranches {
                    remote: remote.clone(),
                    names: remotes,
                });
            }
            return Some(ops);
        }
        close.then(Vec::new)
    }
}

fn section(ui: &mut egui::Ui, title: &str, list: &mut [Candidate], p: &theme::Palette) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(p.text_strong));
        if !list.is_empty() {
            let all = list.iter().all(|c| c.pick);
            if ui.small_button(if all { "None" } else { "All" }).clicked() {
                for c in list.iter_mut() {
                    c.pick = !all;
                }
            }
        }
    });
    for c in list.iter_mut() {
        ui.horizontal(|ui| {
            ui.checkbox(&mut c.pick, RichText::new(&c.name).monospace());
            let why: Vec<String> = c.reasons.iter().map(Reason::text).collect();
            let color = if c.reasons.iter().any(|r| matches!(r, Reason::Stale(_))) {
                p.orange
            } else {
                p.green
            };
            ui.label(RichText::new(why.join(" · ")).small().color(color));
            let days = (chrono::Utc::now().timestamp() - c.when).max(0) / 86_400;
            let age = match days {
                0 => "today".to_string(),
                1..=59 => format!("{days}d ago"),
                _ => format!("{} mo ago", days / 30),
            };
            ui.label(RichText::new(age).small().color(p.faint));
            ui.add(egui::Label::new(RichText::new(&c.subject).small().color(p.faint)).truncate());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_merged_gone_and_stale_branches() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
                .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        let bare = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q", "--bare"])
            .current_dir(bare.path())
            .status()
            .unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&[
            "remote",
            "add",
            "origin",
            &bare.path().display().to_string(),
        ]);
        // merged: a branch at main's tip
        git(&["branch", "done"]);
        // gone: pushed with upstream, then deleted on the remote
        git(&["checkout", "-q", "-b", "squashed"]);
        git(&["commit", "-q", "--allow-empty", "-m", "squashed work"]);
        git(&["push", "-q", "-u", "origin", "squashed", "main"]);
        git(&["push", "-q", "origin", "--delete", "squashed"]);
        git(&["fetch", "-q", "--prune", "origin"]);
        // old, unmerged
        git(&["checkout", "-q", "-b", "old-idea", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "an old idea"]);
        // agent branches are never offered
        git(&["branch", "agent/fix", "main"]);
        git(&["checkout", "-q", "main"]);
        let repo = Repository::open(d).unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .timestamp();
        let c = local_candidates(&repo, Some("origin"), &[], now);
        let got: Vec<(&str, bool)> = c.iter().map(|c| (c.name.as_str(), c.pick)).collect();
        assert_eq!(
            got,
            [("done", true), ("squashed", true), ("old-idea", false)]
        );
        assert_eq!(c[1].reasons, [Reason::Gone("origin/squashed".into())]);
        assert!(matches!(c[2].reasons[..], [Reason::Stale(151)]));
        assert!(
            local_candidates(&repo, Some("origin"), &["old-*".into()], now)
                .iter()
                .all(|c| c.name != "old-idea")
        );
    }
}
