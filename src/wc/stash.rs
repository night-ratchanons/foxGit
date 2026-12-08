//! Stash: the Stash dialog (message, untracked, keep staged, only staged, only the picked
//! files), a stash's files and diffs in History (tracked part = stash vs its base, untracked
//! part = `stash^3`), the sidebar row menu and the git version check for `--staged`.

use super::{WcAction, WcOp};
use crate::app::{Action, Dialog, RepoTab, View};
use crate::git::{ChangeKind, DiffTarget, FileChange, StashInfo};
use crate::theme::{self, pal};
use eframe::egui;
use egui::RichText;
use git2::{Delta, Oid, Repository};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// git version (for `stash push --staged`, git ≥ 2.35)
// ---------------------------------------------------------------------------

static GIT_VERSION: OnceLock<Option<(u32, u32)>> = OnceLock::new();
static ASKED: std::sync::Once = std::sync::Once::new();

/// `git version 2.50.1 (Apple Git-155)` → (2, 50).
pub fn parse_git_version(s: &str) -> Option<(u32, u32)> {
    let v = s
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut it = v.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it
        .next()
        .map(|m| {
            m.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// The git version once known (looked up on a thread the first time this is asked).
pub fn git_version(ctx: &egui::Context) -> Option<Option<(u32, u32)>> {
    ASKED.call_once(|| {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let v = crate::shellenv::check_git()
                .ok()
                .and_then(|s| parse_git_version(&s));
            let _ = GIT_VERSION.set(v);
            ctx.request_repaint();
        });
    });
    GIT_VERSION.get().copied()
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// `On main: fix it` → (Some("main"), "fix it"); `WIP on main: abc1234 subject` →
/// (Some("main"), "abc1234 subject"); anything else → (None, whole message).
pub fn split_message(msg: &str) -> (Option<String>, String) {
    for prefix in ["WIP on ", "On "] {
        if let Some(rest) = msg.strip_prefix(prefix) {
            if let Some((branch, text)) = rest.split_once(": ") {
                if !branch.contains(' ') {
                    return (Some(branch.to_string()), text.to_string());
                }
            }
        }
    }
    (None, msg.to_string())
}

/// The message to store for a renamed stash (keeps the "On <branch>:" part git writes).
pub fn compose_message(branch: Option<&str>, text: &str) -> String {
    let text = text.trim().replace('\n', " ");
    match branch {
        Some(b) => format!("On {b}: {text}"),
        None => text,
    }
}

// ---------------------------------------------------------------------------
// A stash's files
// ---------------------------------------------------------------------------

/// The stash shown in History.
pub struct Shown {
    pub oid: Oid,
    /// Changes to tracked files (stash commit vs the commit it was made on).
    pub tracked: Vec<FileChange>,
    /// Files that were untracked (`stash^3`), if it has that part.
    pub untracked: Vec<FileChange>,
    pub untracked_oid: Option<Oid>,
    /// The commit it was made on.
    pub base: Option<(Oid, String)>,
    pub time: i64,
    pub error: Option<String>,
}

pub fn load(repo: &Repository, oid: Oid) -> Shown {
    let mut s = Shown {
        oid,
        tracked: Vec::new(),
        untracked: Vec::new(),
        untracked_oid: None,
        base: None,
        time: 0,
        error: None,
    };
    let res = (|| -> Result<(), git2::Error> {
        let w = repo.find_commit(oid)?;
        s.time = w.time().seconds();
        let base = w.parent(0)?;
        s.base = Some((
            base.id(),
            base.summary().ok().flatten().unwrap_or("").to_string(),
        ));
        let mut diff = repo.diff_tree_to_tree(Some(&base.tree()?), Some(&w.tree()?), None)?;
        let _ = diff.find_similar(None);
        for d in diff.deltas() {
            let kind = match d.status() {
                Delta::Added => ChangeKind::Added,
                Delta::Deleted => ChangeKind::Deleted,
                Delta::Renamed => ChangeKind::Renamed,
                Delta::Typechange => ChangeKind::TypeChange,
                _ => ChangeKind::Modified,
            };
            let f = if kind == ChangeKind::Deleted {
                d.old_file()
            } else {
                d.new_file()
            };
            if let Some(p) = f.path() {
                s.tracked.push(FileChange {
                    path: p.to_string_lossy().replace('\\', "/"),
                    kind,
                });
            }
        }
        if let Ok(u) = w.parent(2) {
            s.untracked_oid = Some(u.id());
            u.tree()?.walk(git2::TreeWalkMode::PreOrder, |dir, e| {
                if e.kind() == Some(git2::ObjectType::Blob) {
                    s.untracked.push(FileChange {
                        path: format!("{dir}{}", String::from_utf8_lossy(e.name_bytes())),
                        kind: ChangeKind::Untracked,
                    });
                }
                git2::TreeWalkResult::Ok
            })?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        s.error = Some(e.message().to_string());
    }
    s
}

/// Show stash `oid` in History (bottom panel: its files and diffs).
pub fn show(tab: &mut RepoTab, oid: Oid) {
    tab.view = View::History;
    tab.selected_commit = Some(oid);
    tab.commit_files.clear();
    tab.wc.stash = None;
    tab.diff_target = None;
    tab.diff = None;
}

/// The stash's files and diff (History's bottom panel when a stash is selected).
pub fn details(ui: &mut egui::Ui, tab: &mut RepoTab, index: usize, actions: &mut Vec<Action>) {
    let Some(info) = tab.refs.stashes.get(index).cloned() else {
        return;
    };
    if tab.wc.stash.as_ref().is_none_or(|s| s.oid != info.oid) {
        tab.wc.stash = Some(load(&tab.repo.repo, info.oid));
    }
    let Some(shown) = tab.wc.stash.as_ref() else {
        return;
    };
    let tracked = shown.tracked.clone();
    let untracked = shown.untracked.clone();
    let u_oid = shown.untracked_oid;
    let base = shown.base.clone();
    let time = shown.time;
    let error = shown.error.clone();
    // keep the diff on one of the stash's files
    let on_stash = matches!(&tab.diff_target, Some(DiffTarget::Commit { oid, path })
        if (*oid == info.oid && tracked.iter().any(|f| &f.path == path))
            || (Some(*oid) == u_oid && untracked.iter().any(|f| &f.path == path)));
    if !on_stash {
        let first = tracked
            .first()
            .map(|f| (info.oid, f.path.clone()))
            .or_else(|| u_oid.zip(untracked.first().map(|f| f.path.clone())));
        tab.diff_target = first.map(|(oid, path)| DiffTarget::Commit { oid, path });
        tab.reload_diff();
    }

    egui::Panel::left("stash_files")
        .resizable(true)
        .default_size(380.0)
        .size_range(240.0..=700.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("stash_meta_files")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let p = pal(ui);
                    let (branch, text) = split_message(&info.message);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("📦 stash@{{{index}}}"))
                                .monospace()
                                .color(p.purple),
                        );
                        if let Some(b) = &branch {
                            ui.label(
                                RichText::new(format!("{} {b}", theme::BRANCH))
                                    .small()
                                    .color(p.subtext),
                            );
                        }
                    });
                    ui.label(RichText::new(&text).strong().color(p.text_strong));
                    let when = chrono::DateTime::from_timestamp(time, 0)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%d %b %Y %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    if let Some((_, subject)) = &base {
                        ui.label(
                            RichText::new(format!("{when} · made on “{subject}”"))
                                .small()
                                .color(p.faint),
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        stash_buttons(ui, &info, actions);
                    });
                    if let Some(e) = &error {
                        ui.label(RichText::new(e).color(p.red));
                    }
                    ui.separator();
                    let mut list = |ui: &mut egui::Ui, title: &str, files: &[FileChange], src: Oid| {
                        if files.is_empty() {
                            return;
                        }
                        ui.label(
                            RichText::new(format!("{title} · {}", files.len()))
                                .small()
                                .strong()
                                .color(p.faint),
                        );
                        for f in files {
                            let target = DiffTarget::Commit {
                                oid: src,
                                path: f.path.clone(),
                            };
                            let selected = tab.diff_target.as_ref() == Some(&target);
                            let r = crate::views::file_row(ui, f, selected, None).0;
                            if r.clicked() {
                                tab.select_diff(target);
                            }
                            let label = format!("Restore {} from the stash", f.path);
                            r.context_menu(|ui| {
                                let restorable = f.kind != ChangeKind::Deleted;
                                if ui
                                    .add_enabled(
                                        restorable,
                                        egui::Button::new("Restore this file from the stash"),
                                    )
                                    .on_hover_text(
                                        "Puts the stash's version of the file in your working copy (not staged)",
                                    )
                                    .clicked()
                                {
                                    actions.push(Action::Wc(WcAction::StashRestoreFile {
                                        source: src.to_string(),
                                        path: f.path.clone(),
                                        label: label.clone(),
                                    }));
                                    ui.close();
                                }
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(f.path.clone());
                                    ui.close();
                                }
                            });
                        }
                        ui.add_space(6.0);
                    };
                    list(ui, "CHANGES", &tracked, info.oid);
                    if let Some(u) = u_oid {
                        list(ui, "UNTRACKED FILES", &untracked, u);
                    }
                    if tracked.is_empty() && untracked.is_empty() && error.is_none() {
                        ui.label(RichText::new("This stash has no file changes").weak());
                    }
                    // the selected file: restore it in one click
                    if let Some(DiffTarget::Commit { oid, path }) = tab.diff_target.clone() {
                        let deleted = tracked
                            .iter()
                            .any(|f| f.path == path && f.kind == ChangeKind::Deleted);
                        if !deleted && ui.small_button(format!("↺ Restore {path}")).on_hover_text("Put the stash's version of this file in your working copy").clicked() {
                            actions.push(Action::Wc(WcAction::StashRestoreFile {
                                source: oid.to_string(),
                                path: path.clone(),
                                label: format!("Restore {path} from the stash"),
                            }));
                        }
                    }
                });
        });

    egui::CentralPanel::default().show(ui, |ui| {
        crate::diffview::diff_view(ui, tab, actions);
    });
}

fn stash_buttons(ui: &mut egui::Ui, s: &StashInfo, actions: &mut Vec<Action>) {
    let (i, oid) = (s.index, s.oid.to_string());
    let apply = |pop: bool, restore_index: bool| {
        Action::Wc(WcAction::StashApply {
            index: i,
            oid: oid.clone(),
            pop,
            restore_index,
        })
    };
    if ui
        .button("Apply")
        .on_hover_text("Put these changes in your working copy and keep the stash")
        .clicked()
    {
        actions.push(apply(false, false));
    }
    if ui
        .button("Pop")
        .on_hover_text("Apply, then delete the stash (kept if there are conflicts)")
        .clicked()
    {
        actions.push(apply(true, false));
    }
    let more = ui.button("More ▾");
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(240.0);
        menu_items(ui, s, actions);
    });
}

/// Menu entries for a stash (sidebar row and the details' More menu).
pub fn menu_items(ui: &mut egui::Ui, s: &StashInfo, actions: &mut Vec<Action>) {
    let (i, oid) = (s.index, s.oid.to_string());
    let mut push = |ui: &mut egui::Ui, a: WcAction| {
        actions.push(Action::Wc(a));
        ui.close();
    };
    if ui.button("Apply").clicked() {
        push(
            ui,
            WcAction::StashApply {
                index: i,
                oid: oid.clone(),
                pop: false,
                restore_index: false,
            },
        );
    }
    if ui
        .button("Apply and restore staged")
        .on_hover_text("git stash apply --index — what was staged is staged again")
        .clicked()
    {
        push(
            ui,
            WcAction::StashApply {
                index: i,
                oid: oid.clone(),
                pop: false,
                restore_index: true,
            },
        );
    }
    if ui.button("Pop (apply & delete)").clicked() {
        push(
            ui,
            WcAction::StashApply {
                index: i,
                oid: oid.clone(),
                pop: true,
                restore_index: false,
            },
        );
    }
    ui.separator();
    if ui
        .button("Create branch from stash…")
        .on_hover_text("git stash branch — a new branch at the commit the stash was made on, with the stash applied")
        .clicked()
    {
        push(ui, WcAction::StashBranch { index: i, oid: oid.clone() });
    }
    if ui.button("Rename…").clicked() {
        push(
            ui,
            WcAction::StashRename {
                index: i,
                oid: oid.clone(),
                message: s.message.clone(),
            },
        );
    }
    if ui.button("Copy as patch").clicked() {
        push(ui, WcAction::CopyStashPatch(oid.clone()));
    }
    ui.separator();
    if ui.button("Drop…").clicked() {
        push(ui, WcAction::StashDrop { index: i, oid });
    }
}

/// The Confirm dialog for dropping a stash.
pub fn drop_dialog(index: usize, oid: String, message: &str) -> Dialog {
    Dialog::Confirm {
        title: "Drop stash".into(),
        text: format!(
            "Delete stash@{{{index}}} “{message}” permanently?\nIts changes are lost unless you applied them."
        ),
        op: crate::git::Op::Wc(WcOp::StashDrop { index, oid }),
        danger: true,
    }
}

// ---------------------------------------------------------------------------
// Stash dialog
// ---------------------------------------------------------------------------

pub struct StashDialog {
    pub repo: std::path::PathBuf,
    pub message: String,
    pub untracked: bool,
    pub keep_index: bool,
    pub staged: bool,
    pub only_picked: bool,
    /// Files picked in Changes (⌘/Shift-click).
    pub picked: Vec<String>,
    has_staged: bool,
    has_untracked: bool,
    has_changes: bool,
    /// Files with staged and unstaged changes (`--staged` can't take them apart).
    mixed: Vec<String>,
    focus: bool,
}

impl StashDialog {
    pub fn new(tab: &RepoTab) -> StashDialog {
        let st = &tab.status;
        // picked files that still have changes
        let picked: Vec<String> = tab
            .file_sel
            .1
            .iter()
            .filter(|p| st.staged.iter().chain(&st.unstaged).any(|f| &f.path == *p))
            .cloned()
            .collect();
        let mixed = st
            .staged
            .iter()
            .filter(|s| st.unstaged.iter().any(|u| u.path == s.path))
            .map(|f| f.path.clone())
            .collect();
        StashDialog {
            repo: tab.path.clone(),
            message: String::new(),
            untracked: true,
            keep_index: false,
            staged: false,
            only_picked: !picked.is_empty(),
            picked,
            has_staged: !st.staged.is_empty(),
            has_untracked: st.unstaged.iter().any(|f| f.kind == ChangeKind::Untracked),
            has_changes: !st.is_clean(),
            mixed,
            focus: true,
        }
    }

    /// `None` = still open, `Some(None)` = cancelled, `Some(Some(op))` = stash.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Option<WcOp>> {
        let mut result = None;
        let mut open = true;
        let staged_ok = git_version(ctx).map(|v| v.is_none_or(|v| v >= (2, 35)));
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new("Stash changes")
            .id(egui::Id::unique("wc_stash_dialog"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.set_min_width(400.0);
                let p = pal(ui);
                ui.label("Message (optional):");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.message)
                        .hint_text("What are these changes?")
                        .desired_width(f32::INFINITY),
                );
                if self.focus {
                    r.request_focus();
                    self.focus = false;
                }
                ui.add_space(6.0);
                let note = |ui: &mut egui::Ui, t: &str| {
                    ui.indent("note", |ui| {
                        ui.label(RichText::new(t).small().color(p.faint));
                    });
                };
                ui.add_enabled_ui(!self.staged, |ui| {
                    ui.checkbox(&mut self.untracked, "Include untracked files");
                    ui.checkbox(&mut self.keep_index, "Keep staged changes in the working copy")
                        .on_hover_text("--keep-index: what's staged is stashed too, and stays staged");
                });
                let staged_enabled = self.has_staged && staged_ok == Some(true);
                let r = ui.add_enabled(
                    staged_enabled,
                    egui::Checkbox::new(&mut self.staged, "Only staged changes"),
                );
                let r = r.on_hover_text("--staged: stash what's staged, leave everything else");
                if staged_ok == Some(false) {
                    note(ui, "Needs git 2.35 or newer — update git to use this.");
                } else if staged_ok.is_none() {
                    note(ui, "Checking the git version…");
                } else if !self.has_staged {
                    note(ui, "Nothing is staged.");
                }
                if r.changed() && self.staged {
                    self.only_picked = false;
                }
                if self.staged && !self.mixed.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "⚠ git can't stash only the staged part of a file that also has unstaged changes: {}. Stage or unstage those files fully first.",
                            self.mixed.join(", ")
                        ))
                        .small()
                        .color(p.orange),
                    );
                }
                if !self.picked.is_empty() {
                    ui.add_enabled_ui(!self.staged, |ui| {
                        ui.checkbox(
                            &mut self.only_picked,
                            format!("Only the {} picked file(s)", self.picked.len()),
                        );
                    });
                    if self.only_picked && !self.staged {
                        let list: Vec<&str> = self.picked.iter().take(6).map(String::as_str).collect();
                        let more = self.picked.len().saturating_sub(6);
                        note(
                            ui,
                            &format!(
                                "{}{}",
                                list.join(", "),
                                if more > 0 { format!(" and {more} more") } else { String::new() }
                            ),
                        );
                    }
                }
                if !self.has_changes {
                    ui.label(RichText::new("There are no local changes to stash.").color(p.orange));
                } else if !self.has_untracked && self.untracked && !self.staged {
                    // fine — nothing untracked
                }
                let ok = self.has_changes && !(self.staged && !self.mixed.is_empty());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Stash", ok).clicked() || (enter && ok) {
                        result = Some(Some(WcOp::StashPush {
                            message: self.message.clone(),
                            untracked: self.untracked,
                            keep_index: self.keep_index,
                            staged: self.staged,
                            paths: if self.only_picked && !self.staged {
                                self.picked.clone()
                            } else {
                                Vec::new()
                            },
                        }));
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0))).clicked() || esc {
                        result = Some(None);
                    }
                });
            });
        if !open {
            result = Some(None);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wc::ops::tests::{git, setup};
    use std::fs;

    #[test]
    fn versions_and_messages() {
        assert_eq!(
            parse_git_version("git version 2.50.1 (Apple Git-155)"),
            Some((2, 50))
        );
        assert_eq!(
            parse_git_version("git version 2.34.1.windows.1"),
            Some((2, 34))
        );
        assert_eq!(parse_git_version("nope"), None);
        assert_eq!(
            split_message("On main: fix it"),
            (Some("main".into()), "fix it".into())
        );
        assert_eq!(
            split_message("WIP on feat/x: abc1234 subject: with colon"),
            (Some("feat/x".into()), "abc1234 subject: with colon".into())
        );
        assert_eq!(split_message("autostash"), (None, "autostash".into()));
        assert_eq!(
            compose_message(Some("main"), " new\nname "),
            "On main: new name"
        );
        assert_eq!(compose_message(None, "x"), "x");
    }

    #[test]
    fn loads_tracked_and_untracked_parts() {
        let t = setup();
        let d = t.path();
        fs::write(d.join("a.txt"), "one\nchanged\n").unwrap();
        fs::remove_file(d.join("b.txt")).unwrap();
        fs::create_dir(d.join("dir")).unwrap();
        fs::write(d.join("dir/new ไฟล์.txt"), "x\n").unwrap();
        git(d, &["stash", "push", "-q", "-u"]);
        let repo = Repository::open(d).unwrap();
        let oid = repo.refname_to_id("refs/stash").unwrap();
        let s = load(&repo, oid);
        assert!(s.error.is_none(), "{:?}", s.error);
        let tracked: Vec<_> = s
            .tracked
            .iter()
            .map(|f| (f.path.as_str(), f.kind))
            .collect();
        assert_eq!(
            tracked,
            [
                ("a.txt", ChangeKind::Modified),
                ("b.txt", ChangeKind::Deleted)
            ]
        );
        assert_eq!(s.untracked.len(), 1);
        assert_eq!(s.untracked[0].path, "dir/new ไฟล์.txt");
        assert_eq!(s.base.as_ref().map(|b| b.1.as_str()), Some("first"));
        // the untracked part diffs as new files
        let r = crate::git::Repo::open(d).unwrap();
        let diff = r
            .diff(
                &DiffTarget::Commit {
                    oid: s.untracked_oid.unwrap(),
                    path: "dir/new ไฟล์.txt".into(),
                },
                3,
            )
            .unwrap();
        assert_eq!(diff.added, 1);
    }
}
