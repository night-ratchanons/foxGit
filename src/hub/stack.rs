//! Stacked pull requests: a pull request whose base is another open pull request's branch.
//! The list shows them under their parent; a pull request's Conversation tab shows its stack
//! (main ← #12 ← #13 ← #14), which branches are behind the one under them, and **Restack**
//! (`Op::Restack`: `git rebase --update-refs`, then force-push with lease). After the pull
//! request under it was (squash-)merged: retarget to the default branch and drop the merged
//! commits. A new pull request is based on the open pull request its branch was built on.
//! Pure parts unit-tested; git reads via libgit2.

use super::{pr_icon, RepoInfo};
use crate::git::Op;
use crate::github::{self, Pull, PullRef};
use crate::theme;
use eframe::egui;
use egui::{Color32, RichText, Stroke};
use std::path::Path;

fn key(r: &PullRef) -> &str {
    if r.label.is_empty() {
        &r.ref_name
    } else {
        &r.label
    }
}

/// The open pull request whose branch `pr` is based on.
pub(super) fn parent<'a>(pulls: &'a [Pull], pr: &Pull) -> Option<&'a Pull> {
    pulls
        .iter()
        .find(|p| p.number != pr.number && p.state == "open" && key(&p.head) == key(&pr.base))
}

fn children<'a>(pulls: &'a [Pull], pr: &Pull) -> Vec<&'a Pull> {
    pulls
        .iter()
        .filter(|p| p.number != pr.number && p.state == "open" && key(&p.base) == key(&pr.head))
        .collect()
}

/// `pr`'s stack bottom → top: the open pull requests under it, `pr`, then the ones on top of it
/// (the first child where it branches).
pub(super) fn chain(pulls: &[Pull], pr: &Pull) -> Vec<Pull> {
    let mut out: Vec<Pull> = Vec::new();
    let mut cur = pr.clone();
    while let Some(p) = parent(pulls, &cur) {
        if out.len() > 30 || p.number == pr.number || out.iter().any(|x| x.number == p.number) {
            break;
        }
        out.push(p.clone());
        cur = p.clone();
    }
    out.reverse();
    out.push(pr.clone());
    let mut cur = pr.clone();
    while let Some(k) = children(pulls, &cur).first().copied() {
        if out.len() > 60 || out.iter().any(|x| x.number == k.number) {
            break;
        }
        out.push(k.clone());
        cur = k.clone();
    }
    out
}

/// List order: each pull request followed by the ones stacked on it → (index, depth).
pub(super) fn order(pulls: &[Pull]) -> Vec<(usize, usize)> {
    fn visit(
        pulls: &[Pull],
        i: usize,
        depth: usize,
        seen: &mut [bool],
        out: &mut Vec<(usize, usize)>,
    ) {
        if seen[i] {
            return;
        }
        seen[i] = true;
        out.push((i, depth));
        for j in 0..pulls.len() {
            if !seen[j] && pulls[j].state == "open" && key(&pulls[j].base) == key(&pulls[i].head) {
                visit(pulls, j, depth + 1, seen, out);
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = vec![false; pulls.len()];
    for i in 0..pulls.len() {
        if parent(pulls, &pulls[i]).is_none() {
            visit(pulls, i, 0, &mut seen, &mut out);
        }
    }
    for i in 0..pulls.len() {
        visit(pulls, i, 0, &mut seen, &mut out); // a cycle
    }
    out
}

fn same_repo(pr: &Pull, slug: &str) -> bool {
    pr.head.label.is_empty() || pr.head.label.split(':').next() == slug.split('/').next()
}

/// Does commit `child` contain commit `parent`? `None` when one isn't in this clone.
fn contains(repo: &git2::Repository, child: &str, parent: &str) -> Option<bool> {
    let (c, p) = (
        git2::Oid::from_str(child).ok()?,
        git2::Oid::from_str(parent).ok()?,
    );
    if c == p {
        return Some(true);
    }
    repo.find_commit(c).ok()?;
    repo.find_commit(p).ok()?;
    repo.graph_descendant_of(c, p).ok()
}

/// Local branches a force-push would lose commits of: behind or diverged from the remote's.
fn unsafe_locals(repo: &git2::Repository, remote: &str, branches: &[String]) -> Vec<String> {
    let tip = |r: String| repo.find_reference(&r).ok().and_then(|r| r.target());
    branches
        .iter()
        .filter(|b| {
            match (
                tip(format!("refs/heads/{b}")),
                tip(format!("refs/remotes/{remote}/{b}")),
            ) {
                (Some(l), Some(r)) => l != r && !repo.graph_descendant_of(l, r).unwrap_or(false),
                _ => false,
            }
        })
        .cloned()
        .collect()
}

/// The pull request merged under `pr` whose commits `pr`'s branch still has: its base branch's
/// own pull request (merged), or one squash-merged into the default branch from a branch `pr`
/// was built on. Runs on the detail thread.
pub(super) fn merged_below(
    token: &str,
    slug: &str,
    path: &Path,
    remote: Option<&str>,
    default: Option<&str>,
    pr: &Pull,
) -> Option<Pull> {
    let default = default?;
    if pr.state != "open" || !same_repo(pr, slug) {
        return None;
    }
    let owner = slug.split('/').next()?;
    if pr.base.ref_name != default {
        let head = github::query_escape(&format!("{owner}:{}", pr.base.ref_name));
        return github::pulls_where(token, slug, &format!("state=closed&head={head}&per_page=5"))
            .ok()?
            .into_iter()
            .find(|p| p.is_merged());
    }
    let repo = git2::Repository::open(path).ok()?;
    let head = git2::Oid::from_str(&pr.head.sha).ok()?;
    repo.find_commit(head).ok()?;
    let main = remote.and_then(|r| {
        repo.find_reference(&format!("refs/remotes/{r}/{default}"))
            .ok()?
            .target()
    });
    let q = format!(
        "state=closed&base={}&sort=updated&direction=desc&per_page=20",
        github::query_escape(default)
    );
    github::pulls_where(token, slug, &q)
        .ok()?
        .into_iter()
        .filter(|p| p.is_merged() && p.number != pr.number)
        .find(|p| {
            let Ok(sha) = git2::Oid::from_str(&p.head.sha) else {
                return false;
            };
            sha != head
                && repo.graph_descendant_of(head, sha).unwrap_or(false)
                && !main
                    .is_some_and(|m| m == sha || repo.graph_descendant_of(m, sha).unwrap_or(false))
        })
}

/// The open pull request (same repository) whose branch `head` was built on — the closest one —
/// as the base of a new pull request → (number, branch).
pub(super) fn stack_parent(
    path: &Path,
    remote: &str,
    slug: &str,
    head: &str,
    pulls: &[Pull],
) -> Option<(u64, String)> {
    let repo = git2::Repository::open(path).ok()?;
    let me = repo
        .find_reference(&format!("refs/heads/{head}"))
        .ok()?
        .target()?;
    let mut best: Option<(u64, String, git2::Oid)> = None;
    for p in pulls
        .iter()
        .filter(|p| p.state == "open" && p.head.ref_name != head && same_repo(p, slug))
    {
        let Some(tip) = repo
            .find_reference(&format!("refs/remotes/{remote}/{}", p.head.ref_name))
            .ok()
            .and_then(|r| r.target())
        else {
            continue;
        };
        if tip == me || !repo.graph_descendant_of(me, tip).unwrap_or(false) {
            continue;
        }
        let closer = best
            .as_ref()
            .is_none_or(|(_, _, b)| repo.graph_descendant_of(tip, *b).unwrap_or(false));
        if closer {
            best = Some((p.number, p.head.ref_name.clone(), tip));
        }
    }
    best.map(|(n, b, _)| (n, b))
}

// ---------------------------------------------------------------------------- UI

/// A restack waiting for the user's OK.
pub(super) struct Plan {
    title: String,
    text: String,
    pub(super) op: Op,
    /// Point this pull request at this base first.
    pub(super) retarget: Option<(u64, String)>,
}

pub(super) enum CardTodo {
    Open(u64),
    Plan(Box<Plan>),
}

/// The stack card on a pull request's Conversation tab (nothing when it isn't in a stack).
pub(super) fn card(
    ui: &mut egui::Ui,
    info: &RepoInfo,
    chain: &[Pull],
    this: &Pull,
    below: Option<&Pull>,
    default: Option<&str>,
) -> Option<CardTodo> {
    if chain.len() < 2 && below.is_none() {
        return None;
    }
    let p = theme::pal(ui);
    let (Some(slug), Some(remote)) = (info.slug.as_deref(), info.remote.as_deref()) else {
        return None;
    };
    let repo = git2::Repository::open(&info.path).ok();
    let behind: Vec<Option<bool>> = chain
        .iter()
        .enumerate()
        .map(|(i, pr)| {
            if i == 0 {
                return Some(false);
            }
            let r = repo.as_ref()?;
            contains(r, &pr.head.sha, &chain[i - 1].head.sha).map(|c| !c)
        })
        .collect();
    let mut todo = None;
    egui::Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Stack").strong().color(p.text_strong));
                ui.label(
                    RichText::new(format!(
                        "{} pull request{}",
                        chain.len(),
                        if chain.len() == 1 { "" } else { "s" }
                    ))
                    .color(p.faint),
                );
            });
            ui.add_space(4.0);
            let base = chain.first().map_or("", |c| c.base.ref_name.as_str());
            ui.label(
                RichText::new(format!("{} {base}", theme::BRANCH))
                    .monospace()
                    .color(p.subtext),
            );
            for (i, pr) in chain.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(8.0 + 10.0 * i.min(6) as f32);
                    let (icon, color) = pr_icon(pr, p);
                    ui.label(RichText::new(icon).color(color));
                    let text = format!("#{}  {}", pr.number, pr.title);
                    if pr.number == this.number {
                        ui.label(RichText::new(text).strong().color(p.text_strong));
                        ui.label(RichText::new("this one").small().color(p.faint));
                    } else if ui.link(text).clicked() {
                        todo = Some(CardTodo::Open(pr.number));
                    }
                    match behind[i] {
                        Some(true) => {
                            ui.label(
                                RichText::new(format!("⚠ behind #{}", chain[i - 1].number))
                                    .small()
                                    .color(p.orange),
                            );
                        }
                        None => {
                            ui.label(
                                RichText::new("fetch to check").small().color(p.faint),
                            )
                            .on_hover_text("Its commits aren't in this clone yet");
                        }
                        Some(false) => {}
                    }
                });
            }
            let forks = chain.iter().any(|pr| !same_repo(pr, slug));
            let this_at = chain.iter().position(|c| c.number == this.number).unwrap_or(0);
            let plan = if let (Some(b), Some(default)) = (below, default) {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "#{} “{}” was merged into {default}, but this branch still has its commits.",
                        b.number, b.title
                    ))
                    .color(p.orange),
                );
                let members: Vec<String> =
                    chain[this_at..].iter().map(|c| c.head.ref_name.clone()).collect();
                let retarget = (this.base.ref_name != default).then(|| (this.number, default.to_string()));
                Some((
                    format!("Retarget & restack onto {default}"),
                    members,
                    format!("{remote}/{default}"),
                    b.head.sha.clone(),
                    Some(b.number),
                    retarget,
                    format!(
                        "{}FoxLayers drops the commits of #{} and replays {} onto {remote}/{default} \
                         (git rebase --update-refs), then force-pushes with --force-with-lease.",
                        if this.base.ref_name != default {
                            format!("#{} is pointed at {default}. ", this.number)
                        } else {
                            String::new()
                        },
                        b.number,
                        "{members}"
                    ),
                ))
            } else if let Some(i) = behind.iter().position(|b| *b == Some(true)) {
                let parent = &chain[i - 1];
                let members: Vec<String> =
                    chain[i..].iter().map(|c| c.head.ref_name.clone()).collect();
                let onto = format!("{remote}/{}", parent.head.ref_name);
                Some((
                    "Restack".to_string(),
                    members,
                    onto.clone(),
                    onto.clone(),
                    None,
                    None,
                    format!(
                        "FoxLayers replays {} onto {onto} (git rebase --update-refs), then \
                         force-pushes with --force-with-lease.",
                        "{members}"
                    ),
                ))
            } else {
                None
            };
            let Some((label, members, onto, upstream, fetch_pr, retarget, text)) = plan else {
                return;
            };
            let top = chain.last().map(|c| c.head.ref_name.clone()).unwrap_or_default();
            let dangerous = repo
                .as_ref()
                .map(|r| unsafe_locals(r, remote, &members))
                .unwrap_or_default();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let why = if forks {
                    Some("A branch of this stack is on a fork".to_string())
                } else if !dangerous.is_empty() {
                    Some(format!(
                        "Your local {} isn't up to date with {remote} — pull first, or a \
                         force-push would drop commits",
                        dangerous.join(", ")
                    ))
                } else {
                    None
                };
                let r = ui.add_enabled(
                    why.is_none(),
                    egui::Button::new(RichText::new(&label).strong().color(p.on_accent))
                        .fill(p.accent)
                        .stroke(Stroke::NONE),
                );
                let r = match &why {
                    Some(w) => r.on_disabled_hover_text(w),
                    None => r.on_hover_text("Rebase the branches of the stack and push them"),
                };
                if r.clicked() {
                    let locals: Vec<&str> = info.locals.iter().map(|l| l.name.as_str()).collect();
                    let create: Vec<String> = members
                        .iter()
                        .filter(|b| !locals.contains(&b.as_str()))
                        .cloned()
                        .collect();
                    todo = Some(CardTodo::Plan(Box::new(Plan {
                        title: label.clone(),
                        text: format!(
                            "{}\n\nYou end up on {top}. Uncommitted changes are stashed and put back.",
                            text.replace("{members}", &members.join(", "))
                        ),
                        op: Op::Restack {
                            remote: remote.to_string(),
                            top: top.clone(),
                            onto: onto.clone(),
                            upstream: upstream.clone(),
                            fetch_pr,
                            create,
                            push: members.clone(),
                        },
                        retarget: retarget.clone(),
                    })));
                }
                if let Some(w) = &why {
                    ui.label(RichText::new(w).small().color(p.faint));
                }
            });
        });
    ui.add_space(10.0);
    todo
}

/// Asks before a restack; returns the plan when confirmed.
pub(super) fn confirm(ctx: &egui::Context, plan: &mut Option<Plan>) -> Option<Plan> {
    let pl = plan.as_ref()?;
    let p = theme::palette(ctx.global_style().visuals.dark_mode);
    let (mut yes, mut no) = (false, false);
    egui::Modal::new(egui::Id::unique("stack_confirm")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.heading(&pl.title);
        ui.add_space(6.0);
        ui.label(RichText::new(&pl.text).color(p.subtext));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new(&pl.title).strong().color(Color32::WHITE))
                        .fill(p.accent)
                        .stroke(Stroke::NONE),
                )
                .clicked()
            {
                yes = true;
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                no = true;
            }
        });
    });
    if no {
        *plan = None;
    }
    if yes {
        plan.take()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(n: u64, head: &str, base: &str) -> Pull {
        serde_json::from_value(serde_json::json!({
            "number": n, "title": format!("PR {n}"), "state": "open",
            "user": {"login": "me"}, "html_url": "",
            "head": {"ref": head, "sha": "", "label": format!("acme:{head}")},
            "base": {"ref": base, "sha": "", "label": format!("acme:{base}")},
        }))
        .unwrap()
    }

    #[test]
    fn stacks_and_list_order() {
        let pulls = vec![
            pr(14, "part-3", "part-2"),
            pr(20, "other", "main"),
            pr(12, "part-1", "main"),
            pr(13, "part-2", "part-1"),
            pr(15, "part-2b", "part-1"),
        ];
        let nums = |v: Vec<Pull>| v.iter().map(|p| p.number).collect::<Vec<_>>();
        assert_eq!(nums(chain(&pulls, &pulls[3])), [12, 13, 14]);
        assert_eq!(nums(chain(&pulls, &pulls[2])), [12, 13, 14]);
        assert_eq!(nums(chain(&pulls, &pulls[1])), [20]);
        assert_eq!(parent(&pulls, &pulls[0]).map(|p| p.number), Some(13));
        let o: Vec<(u64, usize)> = order(&pulls)
            .into_iter()
            .map(|(i, d)| (pulls[i].number, d))
            .collect();
        assert_eq!(o, [(20, 0), (12, 0), (13, 1), (14, 2), (15, 1)]);
        // a fork's branch with the same name isn't a parent
        let mut fork = pr(30, "part-4", "part-3");
        fork.base.label = "someone:part-3".into();
        assert!(parent(&pulls, &fork).is_none());
    }

    #[test]
    fn picks_the_closest_parent_branch() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        for b in ["part-1", "part-2", "part-3"] {
            git(&["checkout", "-q", "-b", b]);
            git(&["commit", "-q", "--allow-empty", "-m", b]);
            git(&["update-ref", &format!("refs/remotes/origin/{b}"), "HEAD"]);
        }
        let pulls = vec![pr(12, "part-1", "main"), pr(13, "part-2", "part-1")];
        assert_eq!(
            stack_parent(d, "origin", "acme/app", "part-3", &pulls),
            Some((13, "part-2".into()))
        );
        assert_eq!(
            stack_parent(d, "origin", "acme/app", "part-1", &pulls),
            None
        );
        let repo = git2::Repository::open(d).unwrap();
        // local part-2 behind origin/part-2 → unsafe to force-push
        git(&["branch", "-f", "part-2", "part-1"]);
        assert_eq!(
            unsafe_locals(&repo, "origin", &["part-1".into(), "part-2".into()]),
            ["part-2"]
        );
    }
}
