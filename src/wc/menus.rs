//! Context menu entries this package adds to the shared menus (each hooked in with one call):
//! files in Changes (Ignore ▸, Stop tracking and ignore, Copy diff as patch, custom actions),
//! commits (Create patch…, Copy as patch, custom actions), branches (custom actions) and stashes
//! in the sidebar.

use super::actions::{CustomAction, Place};
use super::{ignore, Target, WcAction};
use crate::app::{Action, RepoTab};
use crate::git::{ChangeKind, FileChange, StashInfo};
use eframe::egui;
use std::sync::Arc;

/// Where the app leaves the custom actions (global + the active repository's) each frame.
pub fn actions_id() -> egui::Id {
    egui::Id::unique("wc_custom_actions")
}

/// The custom actions for `place`.
pub fn custom_for(ctx: &egui::Context, place: Place) -> Vec<CustomAction> {
    ctx.data(|d| d.get_temp::<Arc<Vec<CustomAction>>>(actions_id()))
        .map(|v| v.iter().filter(|a| a.fits(place)).cloned().collect())
        .unwrap_or_default()
}

/// One button per custom action (after a separator), for this target.
fn custom_buttons(ui: &mut egui::Ui, place: Place, target: Target, actions: &mut Vec<Action>) {
    let list = custom_for(ui.ctx(), place);
    if list.is_empty() {
        return;
    }
    ui.separator();
    for a in list {
        let r = ui.button(format!("▶ {}", a.name)).on_hover_text(format!(
            "{}{}",
            a.command,
            if a.team {
                "\n(from the repository's .foxgit.yml)"
            } else {
                ""
            }
        ));
        if r.clicked() {
            actions.push(Action::Wc(WcAction::RunCustom {
                name: a.name.clone(),
                target: target.clone(),
            }));
            ui.close();
        }
    }
}

/// Entries for a file of the Staged (`staged`) or Unstaged list. `picked` = the files picked
/// with ⌘/Shift-click when this file is one of them (2 or more), else empty.
pub fn file_menu(
    ui: &mut egui::Ui,
    tab: &RepoTab,
    f: &FileChange,
    picked: &[FileChange],
    staged: bool,
    actions: &mut Vec<Action>,
) {
    let files: Vec<FileChange> = if picked.len() > 1 {
        picked.to_vec()
    } else {
        vec![f.clone()]
    };
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    ui.separator();
    let untracked: Vec<&FileChange> = files
        .iter()
        .filter(|f| f.kind == ChangeKind::Untracked)
        .collect();
    let trackable: Vec<&FileChange> = files
        .iter()
        .filter(|f| {
            !matches!(
                f.kind,
                ChangeKind::Untracked | ChangeKind::Deleted | ChangeKind::Conflicted
            )
        })
        .collect();
    if !staged && !untracked.is_empty() {
        ui.menu_button("Ignore", |ui| {
            ignore_entries(ui, &untracked, false, actions);
            ui.separator();
            ui.menu_button("…only for me (.git/info/exclude)", |ui| {
                ignore_entries(ui, &untracked, true, actions);
            });
        });
    }
    if !trackable.is_empty() {
        let label = match trackable.len() {
            1 => "Stop tracking and ignore…".to_string(),
            n => format!("Stop tracking and ignore {n} files…"),
        };
        if ui
            .button(label)
            .on_hover_text("git rm --cached (the file stays on disk) + add it to .gitignore")
            .clicked()
        {
            let untrack: Vec<String> = trackable.iter().map(|f| f.path.clone()).collect();
            let patterns = untrack.iter().map(|p| ignore::file_pattern(p)).collect();
            actions.push(Action::Wc(WcAction::Ignore {
                patterns,
                exclude: false,
                untrack,
            }));
            ui.close();
        }
    }
    let copy = if files.len() > 1 {
        format!("Copy diff of {} files as patch", files.len())
    } else {
        "Copy diff as patch".into()
    };
    if ui.button(copy).clicked() {
        actions.push(Action::Wc(WcAction::CopyDiff {
            staged,
            paths: paths.clone(),
        }));
        ui.close();
    }
    custom_buttons(
        ui,
        Place::File,
        Target {
            branch: tab.refs.head_name.clone(),
            files: paths,
            ..Default::default()
        },
        actions,
    );
}

fn ignore_entries(
    ui: &mut egui::Ui,
    files: &[&FileChange],
    exclude: bool,
    actions: &mut Vec<Action>,
) {
    let mut push = |ui: &mut egui::Ui, patterns: Vec<String>| {
        actions.push(Action::Wc(WcAction::Ignore {
            patterns,
            exclude,
            untrack: Vec::new(),
        }));
        ui.close();
    };
    if files.len() > 1 {
        if ui.button(format!("These {} files", files.len())).clicked() {
            push(
                ui,
                files
                    .iter()
                    .map(|f| ignore::file_pattern(&f.path))
                    .collect(),
            );
        }
        let mut exts: Vec<String> = files
            .iter()
            .filter_map(|f| ignore::ext_pattern(&f.path))
            .collect();
        exts.sort();
        exts.dedup();
        if !exts.is_empty()
            && ui
                .button(format!("All {} files", exts.join(", ")))
                .clicked()
        {
            push(ui, exts);
        }
        return;
    }
    let path = &files[0].path;
    let file = ignore::file_pattern(path);
    let name = path.rsplit('/').next().unwrap_or(path);
    if ui
        .button(format!("This file ({name})"))
        .on_hover_text(&file)
        .clicked()
    {
        push(ui, vec![file]);
    }
    if let Some(ext) = ignore::ext_pattern(path) {
        if ui.button(format!("All {ext} files")).clicked() {
            push(ui, vec![ext]);
        }
    }
    for dir in ignore::folder_patterns(path).into_iter().take(3) {
        if ui
            .button(format!("Folder {}", dir.trim_start_matches('/')))
            .on_hover_text(&dir)
            .clicked()
        {
            push(ui, vec![dir]);
        }
    }
}

/// Entries for a commit of the history list.
pub fn commit_menu(ui: &mut egui::Ui, oid: &str, branch: &str, actions: &mut Vec<Action>) {
    ui.separator();
    if ui
        .button("Create patch…")
        .on_hover_text("git format-patch — this commit (or it and the newer ones) into a folder")
        .clicked()
    {
        actions.push(Action::Wc(WcAction::CreatePatch(vec![oid.to_string()])));
        ui.close();
    }
    if ui.button("Copy as patch").clicked() {
        actions.push(Action::Wc(WcAction::CopyPatch(vec![oid.to_string()])));
        ui.close();
    }
    custom_buttons(
        ui,
        Place::Commit,
        Target {
            sha: Some(oid.to_string()),
            branch: Some(branch.to_string()).filter(|b| !b.is_empty() && b != "HEAD"),
            ..Default::default()
        },
        actions,
    );
}

/// Entries for a local branch in the sidebar.
pub fn branch_menu(ui: &mut egui::Ui, branch: &str, actions: &mut Vec<Action>) {
    custom_buttons(
        ui,
        Place::Branch,
        Target {
            branch: Some(branch.to_string()),
            ..Default::default()
        },
        actions,
    );
}

/// A stash row of the sidebar: click shows it, right-click has everything else.
pub fn stash_row_menu(r: &egui::Response, s: &StashInfo, actions: &mut Vec<Action>) {
    r.context_menu(|ui| {
        ui.set_min_width(230.0);
        super::stash::menu_items(ui, s, actions);
    });
}
