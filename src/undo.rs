//! Undo: the HEAD reflog read as what happened ("Commit “Fix login”", "Switch from main to
//! feature", "Rebase", "Reset" …), **Undo** for the newest one and **Move here** for any point
//! (`reset --keep`, which refuses to overwrite uncommitted changes; a commit is undone with
//! `reset --soft`, so its changes stay staged), and branches FoxLayers deleted (`git branch <name>
//! <tip>`). libgit2 reads only; `describe` / `plan` are pure and unit-tested.

use crate::git::Op;
use crate::theme;
use eframe::egui;
use egui::RichText;
use git2::{Oid, Repository};

#[derive(Clone, Debug)]
pub struct Entry {
    pub old: Oid,
    pub new: Oid,
    pub message: String,
    pub when: i64,
}

/// HEAD's reflog, newest first.
pub fn entries(repo: &Repository, max: usize) -> Vec<Entry> {
    let Ok(log) = repo.reflog("HEAD") else {
        return Vec::new();
    };
    log.iter()
        .take(max)
        .map(|e| Entry {
            old: e.id_old(),
            new: e.id_new(),
            message: e.message().ok().flatten().unwrap_or("").to_string(),
            when: e.committer().when().seconds(),
        })
        .collect()
}

fn quoted(s: &str) -> String {
    let s = s.trim();
    let short: String = s.chars().take(60).collect();
    if short.len() < s.len() {
        format!("“{short}…”")
    } else {
        format!("“{short}”")
    }
}

/// A reflog message in words.
pub fn describe(msg: &str) -> String {
    let (kind, rest) = msg.split_once(": ").unwrap_or((msg, ""));
    match kind {
        "commit" => format!("Commit {}", quoted(rest)),
        "commit (initial)" => format!("First commit {}", quoted(rest)),
        "commit (amend)" => format!("Amend {}", quoted(rest)),
        "commit (merge)" => format!("Merge commit {}", quoted(rest)),
        "checkout" => match rest
            .strip_prefix("moving from ")
            .and_then(|r| r.split_once(" to "))
        {
            Some((from, to)) => format!("Switch from {} to {}", short_ref(from), short_ref(to)),
            None => "Switch branch".into(),
        },
        "reset" => format!(
            "Reset to {}",
            short_ref(rest.strip_prefix("moving to ").unwrap_or(rest))
        ),
        "cherry-pick" => format!("Cherry-pick {}", quoted(rest)),
        "absorb" => format!("Absorb {}", rest.trim()),
        "revert" => format!("Revert {}", quoted(rest)),
        k if k.starts_with("merge ") => {
            let what = &k["merge ".len()..];
            if rest.starts_with("Fast-forward") {
                format!("Merge {what} (fast-forward)")
            } else {
                format!("Merge {what}")
            }
        }
        k if k.starts_with("pull") => {
            if k.contains("--rebase") || k.contains("rebase") {
                "Pull with rebase".into()
            } else if rest.starts_with("Fast-forward") {
                "Pull (fast-forward)".into()
            } else {
                "Pull".into()
            }
        }
        "rebase (start)" => "Rebase started".into(),
        "rebase (finish)" => match rest.strip_prefix("returning to refs/heads/") {
            Some(b) => format!("Rebase {b}"),
            None => "Rebase finished".into(),
        },
        k if k.starts_with("rebase") => format!("Rebase: {}", rest.trim()),
        _ => msg.to_string(),
    }
}

/// A full commit id → its short form; branch names stay.
fn short_ref(s: &str) -> String {
    let s = s.trim();
    if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        s[..7].to_string()
    } else {
        s.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub label: String,
    pub op: Op,
    /// The undone commit is already on a remote.
    pub warn: Option<String>,
    /// When it happened (unix seconds).
    pub when: i64,
}

/// How to undo the newest reflog entry. `head` = HEAD's commit now (nothing changed since);
/// `pushed(oid)` → a remote-tracking branch has that commit.
pub fn plan(entries: &[Entry], head: Oid, pushed: impl Fn(Oid) -> bool) -> Option<Plan> {
    let e = entries.first()?;
    if e.new != head {
        return None;
    }
    let m = e.message.as_str();
    let warn = |what: &str| {
        pushed(e.new).then(|| {
            format!(
                "{what} is already on the remote — after undoing it here, pushing needs --force."
            )
        })
    };
    if let Some(rest) = m.strip_prefix("checkout: moving from ") {
        let (from, _) = rest.split_once(" to ")?;
        return Some(Plan {
            label: format!("Switch back to {}", short_ref(from)),
            op: Op::Checkout(from.trim().to_string()),
            warn: None,
            when: e.when,
        });
    }
    let rebasing = |x: &str| x.starts_with("rebase") || x.starts_with("pull --rebase");
    if rebasing(m) {
        // back to before the rebase started (`exec git commit --amend` lines of the todo — a
        // reworded commit — log as commits in between)
        let start = entries
            .iter()
            .take_while(|x| rebasing(&x.message) || x.message.starts_with("commit"))
            .position(|x| rebasing(&x.message) && x.message.contains("(start)"))?;
        // FoxLayers's Absorb: fixup commits (`absorb:` entry), then this rebase → back to before
        // both, the absorbed changes staged again
        if let Some(a) = entries
            .get(start + 1)
            .filter(|a| a.message.starts_with("absorb:") && a.new == entries[start].old)
        {
            return Some(Plan {
                label: "Undo absorb".into(),
                op: Op::ResetTo {
                    commit: a.old.to_string(),
                    mode: "soft".into(),
                },
                warn: warn("The rewritten branch"),
                when: e.when,
            });
        }
        return Some(Plan {
            label: "Undo rebase".into(),
            op: Op::ResetTo {
                commit: entries[start].old.to_string(),
                mode: "keep".into(),
            },
            warn: warn("The rebased branch"),
            when: e.when,
        });
    }
    if m.starts_with("commit (initial)") || e.old.is_zero() {
        return None;
    }
    if m.starts_with("commit: ") || m.starts_with("commit (amend): ") {
        let amend = m.starts_with("commit (amend)");
        let subject = m.split_once(": ").map(|x| x.1).unwrap_or("");
        return Some(Plan {
            label: if amend {
                "Undo amend".into()
            } else {
                format!("Undo commit {}", quoted(subject))
            },
            op: Op::ResetTo {
                commit: e.old.to_string(),
                mode: "soft".into(),
            },
            warn: warn("This commit"),
            when: e.when,
        });
    }
    Some(Plan {
        label: format!("Undo {}", lower_first(&describe(m))),
        op: Op::ResetTo {
            commit: e.old.to_string(),
            mode: "keep".into(),
        },
        warn: warn("It"),
        when: e.when,
    })
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Is `oid` on any remote-tracking branch?
pub fn on_remote(repo: &Repository, oid: Oid) -> bool {
    let Ok(refs) = repo.references_glob("refs/remotes/*") else {
        return false;
    };
    refs.flatten()
        .filter_map(|r| r.target())
        .any(|t| t == oid || repo.graph_descendant_of(t, oid).unwrap_or(false))
}

/// Undo history window: the reflog, with Move here / New branch here per entry.
pub struct History {
    pub repo: std::path::PathBuf,
    branch: Option<String>,
    list: Vec<Entry>,
}

pub enum HistoryTodo {
    Run(Op, String),
    NewBranch(String),
}

impl History {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let repo = Repository::open(path).map_err(|e| e.message().to_string())?;
        let branch = repo
            .head()
            .ok()
            .filter(|h| h.is_branch())
            .and_then(|h| h.shorthand().ok().map(String::from));
        Ok(Self {
            repo: path.to_path_buf(),
            branch,
            list: entries(&repo, 200),
        })
    }

    /// `Some(None)` = closed.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Option<HistoryTodo>> {
        let p = theme::palette(ctx.global_style().visuals.dark_mode);
        let mut out = None;
        let mut open = true;
        egui::Window::new("Undo history")
            .open(&mut open)
            .default_size([620.0, 480.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(match &self.branch {
                        Some(b) => format!(
                            "Everything HEAD went through, newest first. Move here puts {b} back \
                             at that point (reset --keep: uncommitted changes are kept, or it \
                             stops). New branch here recovers lost commits."
                        ),
                        None => "Everything HEAD went through, newest first.".into(),
                    })
                    .small()
                    .color(p.subtext),
                );
                ui.add_space(6.0);
                let now = chrono::Utc::now().timestamp();
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(
                    ui,
                    26.0,
                    self.list.len(),
                    |ui, rows| {
                        for i in rows {
                            let e = &self.list[i];
                            ui.horizontal(|ui| {
                                ui.set_height(26.0);
                                let sha = e.new.to_string();
                                ui.label(
                                    RichText::new(&sha[..7]).monospace().color(p.accent_hover),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(describe(&e.message)).color(if i == 0 {
                                            p.text_strong
                                        } else {
                                            p.text
                                        }),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("New branch here…").clicked() {
                                            out = Some(HistoryTodo::NewBranch(sha.clone()));
                                        }
                                        if i > 0
                                            && self.branch.is_some()
                                            && ui.small_button("Move here").clicked()
                                        {
                                            out = Some(HistoryTodo::Run(
                                                Op::ResetTo {
                                                    commit: sha.clone(),
                                                    mode: "keep".into(),
                                                },
                                                describe(&e.message),
                                            ));
                                        }
                                        ui.label(
                                            RichText::new(ago(now - e.when)).small().color(p.faint),
                                        );
                                    },
                                );
                            });
                        }
                    },
                );
            });
        if out.is_some() {
            return Some(out);
        }
        (!open).then_some(None)
    }
}

fn ago(secs: i64) -> String {
    match secs.max(0) {
        0..=59 => "just now".into(),
        s @ 60..=3599 => format!("{}m ago", s / 60),
        s @ 3600..=86_399 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(old: u8, new: u8, msg: &str) -> Entry {
        let oid = |b: u8| Oid::from_bytes(&[b; 20]).unwrap();
        Entry {
            old: oid(old),
            new: oid(new),
            message: msg.into(),
            when: 100,
        }
    }

    #[test]
    fn describes_reflog_messages() {
        assert_eq!(describe("commit: Fix login"), "Commit “Fix login”");
        assert_eq!(
            describe("checkout: moving from main to feature/x"),
            "Switch from main to feature/x"
        );
        assert_eq!(
            describe("merge feature: Fast-forward"),
            "Merge feature (fast-forward)"
        );
        assert_eq!(
            describe("rebase (finish): returning to refs/heads/topic"),
            "Rebase topic"
        );
        assert_eq!(describe("pull --rebase (finish): x"), "Pull with rebase");
        assert_eq!(describe("reset: moving to HEAD~1"), "Reset to HEAD~1");
    }

    #[test]
    fn plans_the_undo() {
        let oid = |b: u8| Oid::from_bytes(&[b; 20]).unwrap();
        let never = |_| false;
        // a commit → soft reset to before it
        let p = plan(&[e(1, 2, "commit: Fix login")], oid(2), never).unwrap();
        assert_eq!(p.label, "Undo commit “Fix login”");
        assert_eq!(
            p.op,
            Op::ResetTo {
                commit: oid(1).to_string(),
                mode: "soft".into()
            }
        );
        assert!(p.warn.is_none());
        // already pushed → a warning
        assert!(plan(&[e(1, 2, "commit: x")], oid(2), |_| true)
            .unwrap()
            .warn
            .is_some());
        // HEAD moved since → nothing to undo
        assert!(plan(&[e(1, 2, "commit: x")], oid(3), never).is_none());
        // switching branches → switch back
        let p = plan(
            &[e(1, 2, "checkout: moving from main to topic")],
            oid(2),
            never,
        )
        .unwrap();
        assert_eq!(p.op, Op::Checkout("main".into()));
        // a rebase → back to before its start
        let list = [
            e(4, 5, "rebase (finish): returning to refs/heads/topic"),
            e(3, 4, "rebase (pick): two"),
            e(2, 3, "rebase (start): checkout main"),
            e(1, 2, "commit: two"),
        ];
        let p = plan(&list, oid(5), never).unwrap();
        assert_eq!(p.label, "Undo rebase");
        assert_eq!(
            p.op,
            Op::ResetTo {
                commit: oid(2).to_string(),
                mode: "keep".into()
            }
        );
        // a reworded commit (exec git commit --amend) in the middle of it
        let list = [
            e(5, 6, "rebase (finish): returning to refs/heads/topic"),
            e(4, 5, "rebase (pick): three"),
            e(3, 4, "commit (amend): Two, better"),
            e(2, 3, "rebase (start): checkout 1111111"),
            e(1, 2, "commit: three"),
        ];
        let p = plan(&list, oid(6), never).unwrap();
        assert_eq!(p.label, "Undo rebase");
        assert_eq!(
            p.op,
            Op::ResetTo {
                commit: oid(2).to_string(),
                mode: "keep".into()
            }
        );
        // Absorb: its fixups + the autosquash rebase → back to before both, softly
        let list = [
            e(4, 5, "rebase (finish): returning to refs/heads/topic"),
            e(
                3,
                4,
                "rebase (fixup): # This is a combination of 2 commits.",
            ),
            e(2, 3, "rebase (start): checkout 2222222"),
            e(1, 2, "absorb: 2 changes into 1 commit"),
            e(0, 1, "commit: one"),
        ];
        let p = plan(&list, oid(5), never).unwrap();
        assert_eq!(p.label, "Undo absorb");
        assert_eq!(
            p.op,
            Op::ResetTo {
                commit: oid(1).to_string(),
                mode: "soft".into()
            }
        );
        assert_eq!(
            describe("absorb: 2 changes into 1 commit"),
            "Absorb 2 changes into 1 commit"
        );
        // a merge → reset --keep
        let p = plan(
            &[e(1, 2, "merge topic: Merge made by the 'ort' strategy.")],
            oid(2),
            never,
        )
        .unwrap();
        assert_eq!(p.label, "Undo merge topic");
        // the first commit can't be undone this way
        assert!(plan(&[e(0, 2, "commit (initial): first")], oid(2), never).is_none());
    }
}
