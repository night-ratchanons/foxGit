//! App side of the working-copy package (`crate::wc`): applying `WcAction`s, its windows (Stash,
//! rename / branch from stash, Apply patch, Create patch, .gitignore templates, message template,
//! custom action prompt), the Repository menu / palette / Settings entries, saved settings and
//! the `FOXGIT_DEMO` states.

#[cfg(debug_assertions)]
use super::View;
use super::{Action, Dialog, FoxGitApp, JobKind};
use crate::git::{CmdOutput, Op};
use crate::palette::{Cmd, Item};
use crate::theme::{self, pal};
use crate::wc::actions::{self as cact, CustomAction, Place, Vars};
use crate::wc::{ignore, patch, stash, Target, WcAction, WcOp};
use eframe::egui;
use egui::RichText;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// Saved with the app (`Saved::wc`).
#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub struct WcSaved {
    #[serde(default)]
    pub actions: Vec<CustomAction>,
    /// FoxLayers's own commit message template per repository.
    #[serde(default)]
    pub templates: Vec<(PathBuf, String)>,
    /// Folder the last patches went into.
    #[serde(default)]
    pub patch_dir: Option<String>,
}

#[derive(Default)]
pub struct WcState {
    pub saved: WcSaved,
    team: cact::TeamCache,
    stash: Option<stash::StashDialog>,
    small: Option<Small>,
    apply: Option<ApplyWin>,
    create: Option<CreateWin>,
    templates: Option<TemplateWin>,
    template_edit: Option<TemplateEdit>,
    /// Patches being made for the clipboard: Ok((text, what)).
    clip: Vec<Receiver<Result<(String, String), String>>>,
    /// Settings → Custom actions editor: (index in `saved.actions` or None = new, draft).
    editing: Option<(Option<usize>, CustomAction)>,
    confirm_remove: Option<usize>,
    /// Scroll Settings to the custom actions (opened from the Repository menu).
    scroll_to_actions: bool,
}

impl WcState {
    pub fn new(saved: WcSaved) -> Self {
        WcState {
            saved,
            ..Default::default()
        }
    }
}

/// A one-field dialog.
enum SmallKind {
    RenameStash {
        index: usize,
        oid: String,
        branch: Option<String>,
    },
    StashBranch {
        index: usize,
        oid: String,
    },
    /// A custom action asking for `$PROMPT` (and confirming when it should).
    Prompt(CustomAction, Vars),
    /// A custom action that wants a confirmation.
    Confirm(CustomAction, Vars),
}

struct Small {
    kind: SmallKind,
    repo: PathBuf,
    text: String,
    focus: bool,
}

struct ApplyWin {
    repo: PathBuf,
    file: PathBuf,
    bytes: Vec<u8>,
    summary: patch::Summary,
    /// 0 = working copy, 1 = index, 2 = as commits (git am).
    mode: usize,
    three_way: bool,
    check: Option<(usize, Receiver<CmdOutput>)>,
    result: Option<(usize, CmdOutput)>,
}

struct CreateWin {
    repo: PathBuf,
    shas: Vec<String>,
    /// The commit and the newer ones up to HEAD (when there is one commit).
    newer: Vec<String>,
    range: bool,
    dir: String,
    label: String,
}

struct TemplateWin {
    repo: PathBuf,
    picked: Vec<bool>,
    existing: String,
}

struct TemplateEdit {
    repo: PathBuf,
    text: String,
    git_template: Option<String>,
}

/// `-- this is what runs` preview of a custom action.
fn preview(a: &CustomAction, v: &Vars) -> Result<String, String> {
    cact::expand(&a.command, v, cact::quote)
}

fn valid_branch_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && !n.contains(|c: char| c.is_whitespace() || "~^:?*[\\".contains(c))
        && !n.starts_with(['-', '/'])
        && !n.ends_with(['/', '.'])
        && !n.contains("..")
        && !n.contains("@{")
        && !n.ends_with(".lock")
}

impl FoxGitApp {
    fn wc_enqueue(&mut self, repo: &Path, op: WcOp, refresh: bool) {
        let tab_id = self
            .tabs
            .iter()
            .find(|t| t.path == repo)
            .map(|t| t.id)
            .filter(|_| refresh);
        self.enqueue(tab_id, repo.to_path_buf(), JobKind::Op(Op::Wc(op)));
    }

    fn wc_active_path(&self) -> Option<PathBuf> {
        self.tabs
            .get(self.active)
            .filter(|_| !self.show_launcher)
            .map(|t| t.path.clone())
    }

    /// Every frame: share the custom actions with the menus, the repository's own template with
    /// its commit box, and put finished clipboard patches on the clipboard.
    pub(super) fn wc_frame(&mut self, ctx: &egui::Context) {
        let mut list = self.wc.saved.actions.clone();
        if let Some(path) = self.wc_active_path() {
            self.wc.team.refresh(&path);
            list.extend(self.wc.team.actions.iter().cloned());
            let own = self
                .wc
                .saved
                .templates
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, t)| t.clone());
            if let Some(tab) = self.tabs.get_mut(self.active) {
                if tab.wc.commit.own_template != own {
                    tab.wc.commit.own_template = own;
                    tab.wc.commit.template_changed();
                }
            }
        }
        ctx.data_mut(|d| d.insert_temp(crate::wc::menus::actions_id(), Arc::new(list)));
        let mut notes = Vec::new();
        self.wc.clip.retain(|rx| match rx.try_recv() {
            Ok(Ok((text, what))) => {
                ctx.copy_text(text);
                notes.push((format!("Copied {what} to the clipboard"), true));
                false
            }
            Ok(Err(e)) => {
                notes.push((e, false));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        if !self.wc.clip.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        for (t, ok) in notes {
            self.notify(t, ok);
        }
    }

    pub(super) fn wc_action(&mut self, a: WcAction, ctx: &egui::Context) {
        let Some(i) = (!self.tabs.is_empty()).then_some(self.active) else {
            return;
        };
        let repo = self.tabs[i].path.clone();
        match a {
            WcAction::StashDialog => {
                if self.tabs[i].status.is_clean() {
                    self.notify("No local changes to stash".into(), false);
                } else {
                    self.wc.stash = Some(stash::StashDialog::new(&self.tabs[i]));
                }
            }
            WcAction::StashApply {
                index,
                oid,
                pop,
                restore_index,
            } => self.wc_enqueue(
                &repo,
                WcOp::StashApply {
                    index,
                    oid,
                    pop,
                    restore_index,
                },
                true,
            ),
            WcAction::StashRename {
                index,
                oid,
                message,
            } => {
                let (branch, text) = stash::split_message(&message);
                self.wc.small = Some(Small {
                    kind: SmallKind::RenameStash { index, oid, branch },
                    repo,
                    text,
                    focus: true,
                });
            }
            WcAction::StashBranch { index, oid } => {
                self.wc.small = Some(Small {
                    kind: SmallKind::StashBranch { index, oid },
                    repo,
                    text: String::new(),
                    focus: true,
                });
            }
            WcAction::StashDrop { index, oid } => {
                let msg = self.tabs[i]
                    .refs
                    .stashes
                    .get(index)
                    .map(|s| s.message.clone())
                    .unwrap_or_default();
                self.dialog = Some(stash::drop_dialog(index, oid, &msg));
            }
            WcAction::StashRestoreFile {
                source,
                path,
                label,
            } => {
                let tab = &self.tabs[i];
                let changed = tab
                    .status
                    .staged
                    .iter()
                    .chain(&tab.status.unstaged)
                    .any(|f| f.path == path);
                let tracked = tab
                    .repo
                    .repo
                    .index()
                    .ok()
                    .is_some_and(|ix| ix.get_path(Path::new(&path), 0).is_some());
                let on_disk = tab.path.join(&path).exists();
                let op = WcOp::StashRestore {
                    source,
                    path: path.clone(),
                    label,
                };
                if changed || (on_disk && !tracked) {
                    self.dialog = Some(Dialog::Confirm {
                        title: "Restore from the stash".into(),
                        text: format!(
                            "{path} has changes in your working copy.\nReplace it with the stash's version? Your current version is lost."
                        ),
                        op: Op::Wc(op),
                        danger: true,
                    });
                } else {
                    self.wc_enqueue(&repo, op, true);
                }
            }
            WcAction::Ignore {
                patterns,
                exclude,
                untrack,
            } => {
                let label = if !untrack.is_empty() {
                    match untrack.len() {
                        1 => format!("Stop tracking {}", untrack[0]),
                        n => format!("Stop tracking {n} files"),
                    }
                } else if patterns.len() == 1 {
                    format!("Ignore {}", patterns[0])
                } else {
                    format!("Ignore {} patterns", patterns.len())
                };
                let n = untrack.len();
                let op = WcOp::Ignore {
                    exclude,
                    lines: patterns,
                    untrack,
                    label,
                };
                if n > 0 {
                    self.dialog = Some(Dialog::Confirm {
                        title: "Stop tracking and ignore".into(),
                        text: format!(
                            "Stop tracking {n} file(s) and add them to .gitignore?\n\nThe files stay on your disk, but the next commit removes them from the repository — for everyone who pulls it."
                        ),
                        op: Op::Wc(op),
                        danger: true,
                    });
                } else {
                    self.wc_enqueue(&repo, op, true);
                }
            }
            WcAction::EditGitignore => {
                let file = repo.join(".gitignore");
                if !file.exists() {
                    if let Err(e) = std::fs::write(&file, "") {
                        self.notify(format!("Could not create .gitignore: {e}"), false);
                        return;
                    }
                }
                match crate::editor::EditState::open(&repo, ".gitignore") {
                    Ok(st) => self.tabs[i].edit = Some(st),
                    Err(e) => self.notify(e, false),
                }
            }
            WcAction::IgnoreTemplates => {
                self.wc.templates = Some(TemplateWin {
                    existing: std::fs::read_to_string(repo.join(".gitignore")).unwrap_or_default(),
                    repo,
                    picked: vec![false; ignore::TEMPLATES.len()],
                });
            }
            WcAction::CreatePatch(shas) => {
                let r = &self.tabs[i].repo.repo;
                // git format-patch leaves merge commits out
                let merge = |s: &String| {
                    git2::Oid::from_str(s)
                        .and_then(|o| r.find_commit(o))
                        .is_ok_and(|c| c.parent_count() > 1)
                };
                if shas.iter().all(merge) {
                    self.notify(
                        "A merge commit has no patch of its own — pick the commits it merged"
                            .into(),
                        false,
                    );
                    return;
                }
                let newer = if shas.len() == 1 {
                    patch::commits_to_head(r, &shas[0])
                } else {
                    Vec::new()
                };
                let label = match shas.len() {
                    1 => self.tabs[i]
                        .commit_by_oid(
                            git2::Oid::from_str(&shas[0]).unwrap_or(git2::Oid::ZERO_SHA1),
                        )
                        .map(|c| format!("{} {}", c.short, c.summary))
                        .unwrap_or_else(|| shas[0][..7.min(shas[0].len())].to_string()),
                    n => format!("{n} commits"),
                };
                let dir = self
                    .wc
                    .saved
                    .patch_dir
                    .clone()
                    .unwrap_or_else(super::dirs_home);
                self.wc.create = Some(CreateWin {
                    repo,
                    shas,
                    newer,
                    range: false,
                    dir,
                    label,
                });
            }
            WcAction::CopyPatch(shas) => {
                let (tx, rx) = channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let res = (|| {
                        let r = git2::Repository::open(&repo).map_err(|e| e.to_string())?;
                        let mut text = String::new();
                        for run in patch::format_patch_runs(&r, &shas, true) {
                            let mut args = vec!["format-patch".to_string()];
                            args.extend(run);
                            let out = crate::git::run_git(&repo, &args, None);
                            if !out.ok {
                                return Err(format!("git format-patch failed: {}", out.text));
                            }
                            text.push_str(&out.text);
                            text.push('\n');
                        }
                        if text.trim().is_empty() {
                            return Err("Nothing to copy (merge commits have no patch)".into());
                        }
                        Ok((text, format!("{} patch(es)", shas.len())))
                    })();
                    let _ = tx.send(res);
                    ctx.request_repaint();
                });
                self.wc.clip.push(rx);
            }
            WcAction::CopyStashPatch(oid) => {
                let res = git2::Oid::from_str(&oid)
                    .map_err(|e| e.to_string())
                    .and_then(|o| patch::stash_diff(&self.tabs[i].repo.repo, o));
                match res {
                    Ok(t) => {
                        ctx.copy_text(t);
                        self.notify("Copied the stash as a patch".into(), true);
                    }
                    Err(e) => self.notify(e, false),
                }
            }
            WcAction::CopyDiff { staged, paths } => {
                match patch::working_diff(&self.tabs[i].repo.repo, staged, &paths) {
                    Ok(t) => {
                        ctx.copy_text(t);
                        self.notify(
                            format!("Copied the diff of {} file(s) as a patch", paths.len()),
                            true,
                        );
                    }
                    Err(e) => self.notify(e, false),
                }
            }
            WcAction::ApplyPatch => {
                let picked = rfd::FileDialog::new()
                    .set_title("Apply patch — pick a .patch, .diff or mailbox file")
                    .set_directory(
                        self.wc
                            .saved
                            .patch_dir
                            .clone()
                            .unwrap_or_else(super::dirs_home),
                    )
                    .pick_file();
                if let Some(f) = picked {
                    self.wc_open_apply(&repo, &f, ctx);
                }
            }
            WcAction::RunCustom { name, target } => self.wc_start_custom(&name, target, ctx),
            WcAction::EditCustomActions => {
                self.settings.open = true;
                self.wc.scroll_to_actions = true;
            }
            WcAction::EditTemplate => {
                let own = self
                    .wc
                    .saved
                    .templates
                    .iter()
                    .find(|(p, _)| *p == repo)
                    .map(|(_, t)| t.clone());
                let git_template =
                    crate::wc::commitx::load_template(&self.tabs[i].repo.repo, &repo, None);
                self.wc.template_edit = Some(TemplateEdit {
                    text: own.or_else(|| git_template.clone()).unwrap_or_default(),
                    git_template,
                    repo,
                });
            }
        }
    }

    fn wc_open_apply(&mut self, repo: &Path, file: &Path, ctx: &egui::Context) {
        match std::fs::metadata(file) {
            Ok(m) if m.len() > 50 * 1024 * 1024 => {
                self.notify(
                    "That file is too big to be a patch (over 50 MB)".into(),
                    false,
                );
                return;
            }
            Err(e) => {
                self.notify(format!("Cannot read {}: {e}", file.display()), false);
                return;
            }
            _ => {}
        }
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                self.notify(format!("Cannot read {}: {e}", file.display()), false);
                return;
            }
        };
        let summary = patch::summarize(&String::from_utf8_lossy(&bytes));
        // what git apply gets (git am reads the file itself)
        let bytes = match String::from_utf8(bytes) {
            Ok(t) => patch::diff_only(&t).into_bytes(),
            Err(e) => e.into_bytes(),
        };
        if summary.files.is_empty() {
            self.notify(
                format!(
                    "{} doesn't look like a patch (no file changes found)",
                    file.display()
                ),
                false,
            );
            return;
        }
        if let Some(dir) = file.parent() {
            self.wc.saved.patch_dir = Some(dir.display().to_string());
        }
        let mut w = ApplyWin {
            repo: repo.to_path_buf(),
            file: file.to_path_buf(),
            mode: if summary.commits > 0 { 2 } else { 0 },
            three_way: true,
            summary,
            bytes,
            check: None,
            result: None,
        };
        start_check(&mut w, ctx);
        self.wc.apply = Some(w);
    }

    fn wc_find_action(&self, name: &str) -> Option<CustomAction> {
        self.wc
            .team
            .actions
            .iter()
            .chain(&self.wc.saved.actions)
            .find(|a| a.name == name)
            .cloned()
    }

    fn wc_vars(&self, target: Target) -> Option<Vars> {
        let tab = self.tabs.get(self.active)?;
        let branch = target.branch.or_else(|| {
            (!tab.refs.head_detached)
                .then(|| tab.refs.head_name.clone())
                .flatten()
        });
        let remote = branch
            .as_ref()
            .and_then(|b| tab.refs.locals.iter().find(|l| &l.name == b))
            .and_then(|l| l.upstream.as_deref())
            .and_then(|u| super::upstream_remote(&tab.refs.remote_names, u))
            .or_else(|| {
                tab.refs
                    .remote_names
                    .iter()
                    .find(|r| *r == "origin")
                    .cloned()
            })
            .or_else(|| tab.refs.remote_names.first().cloned());
        Some(Vars {
            repo: tab.path.display().to_string(),
            sha: target.sha,
            branch,
            files: target.files,
            remote,
            prompt: None,
        })
    }

    fn wc_start_custom(&mut self, name: &str, target: Target, ctx: &egui::Context) {
        let (Some(a), Some(vars)) = (self.wc_find_action(name), self.wc_vars(target)) else {
            self.notify(format!("The custom action “{name}” is gone"), false);
            return;
        };
        let Some(repo) = self.wc_active_path() else {
            return;
        };
        if a.needs_prompt() {
            self.wc.small = Some(Small {
                kind: SmallKind::Prompt(a, vars),
                repo,
                text: String::new(),
                focus: true,
            });
        } else if let Err(e) = preview(&a, &vars) {
            self.notify(format!("{}: {e}", a.name), false);
        } else if a.confirm {
            self.wc.small = Some(Small {
                kind: SmallKind::Confirm(a, vars),
                repo,
                text: String::new(),
                focus: false,
            });
        } else {
            self.wc_run_custom(&a, &vars, &repo, ctx);
        }
    }

    fn wc_run_custom(&mut self, a: &CustomAction, vars: &Vars, repo: &Path, ctx: &egui::Context) {
        let cmd = match preview(a, vars) {
            Ok(c) => c,
            Err(e) => return self.notify(format!("{}: {e}", a.name), false),
        };
        if a.terminal {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.path == repo) {
                let dir = tab.path.clone();
                if let Err(e) = tab.run.start(&dir, ctx, &a.name, Some(&cmd)) {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
        } else {
            self.wc_enqueue(
                repo,
                WcOp::Shell {
                    name: a.name.clone(),
                    command: cmd,
                },
                a.refresh,
            );
        }
    }

    /// Repository menu (☰) entries.
    pub(super) fn wc_repo_menu(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.wc_active_path().is_none() {
            return;
        }
        ui.separator();
        let mut push = |ui: &mut egui::Ui, a: WcAction| {
            actions.push(Action::Wc(a));
            ui.close();
        };
        if ui.button("Edit .gitignore").clicked() {
            push(ui, WcAction::EditGitignore);
        }
        if ui.button("Add .gitignore template…").clicked() {
            push(ui, WcAction::IgnoreTemplates);
        }
        if ui.button("Apply patch…").clicked() {
            push(ui, WcAction::ApplyPatch);
        }
        let list = crate::wc::menus::custom_for(ui.ctx(), Place::Repo);
        ui.menu_button("Custom actions", |ui| {
            for a in &list {
                if ui
                    .button(format!("▶ {}", a.name))
                    .on_hover_text(&a.command)
                    .clicked()
                {
                    actions.push(Action::Wc(WcAction::RunCustom {
                        name: a.name.clone(),
                        target: Target::default(),
                    }));
                    ui.close();
                }
            }
            if !list.is_empty() {
                ui.separator();
            }
            if ui.button("Edit custom actions…").clicked() {
                actions.push(Action::Wc(WcAction::EditCustomActions));
                ui.close();
            }
        });
    }

    pub(super) fn wc_palette_items(&mut self, v: &mut Vec<Item>) {
        let wc = |a| Cmd::Wc(a);
        v.push(Item::new("Git", "Apply patch…", wc(WcAction::ApplyPatch)));
        v.push(Item::new(
            "Git",
            "Edit .gitignore",
            wc(WcAction::EditGitignore),
        ));
        v.push(Item::new(
            "Git",
            "Add .gitignore template…",
            wc(WcAction::IgnoreTemplates),
        ));
        v.push(Item::new(
            "Git",
            "Commit message template…",
            wc(WcAction::EditTemplate),
        ));
        let mut list = self.wc.saved.actions.clone();
        list.extend(self.wc.team.actions.iter().cloned());
        for a in list.into_iter().filter(|a| a.fits(Place::Palette)) {
            v.push(
                Item::new(
                    "Custom action",
                    format!("▶ {}", a.name),
                    wc(WcAction::RunCustom {
                        name: a.name.clone(),
                        target: Target::default(),
                    }),
                )
                .hint(a.command),
            );
        }
    }

    // ------------------------------------------------------------------ windows

    pub(super) fn wc_windows(&mut self, ctx: &egui::Context) {
        if let Some(d) = &mut self.wc.stash {
            if let Some(res) = d.ui(ctx) {
                let repo = d.repo.clone();
                self.wc.stash = None;
                if let Some(op) = res {
                    self.wc_enqueue(&repo, op, true);
                }
            }
        }
        self.wc_small_window(ctx);
        self.wc_apply_window(ctx);
        self.wc_create_window(ctx);
        self.wc_templates_window(ctx);
        self.wc_template_edit_window(ctx);
    }

    fn wc_small_window(&mut self, ctx: &egui::Context) {
        let Some(s) = &mut self.wc.small else {
            return;
        };
        let title = match &s.kind {
            SmallKind::RenameStash { index, .. } => format!("Rename stash@{{{index}}}"),
            SmallKind::StashBranch { index, .. } => format!("Branch from stash@{{{index}}}"),
            SmallKind::Prompt(a, _) | SmallKind::Confirm(a, _) => a.name.clone(),
        };
        let locals: Vec<String> = self
            .tabs
            .iter()
            .find(|t| t.path == s.repo)
            .map(|t| t.refs.locals.iter().map(|b| b.name.clone()).collect())
            .unwrap_or_default();
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut close = false;
        let mut ok_clicked = false;
        let mut open = true;
        egui::Window::new(title)
            .id(egui::Id::unique("wc_small"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.set_min_width(400.0);
                let p = pal(ui);
                let mut field = |ui: &mut egui::Ui, text: &mut String, hint: &str| {
                    let r = ui.add(
                        egui::TextEdit::singleline(text)
                            .hint_text(hint)
                            .desired_width(f32::INFINITY),
                    );
                    if s.focus {
                        r.request_focus();
                        s.focus = false;
                    }
                };
                let ok = match &s.kind {
                    SmallKind::RenameStash { .. } => {
                        ui.label("New message:");
                        field(ui, &mut s.text, "What's in this stash?");
                        ui.label(
                            RichText::new("The renamed stash moves to the top of the list (stash@{0}).")
                                .small()
                                .color(p.faint),
                        );
                        !s.text.trim().is_empty()
                    }
                    SmallKind::StashBranch { .. } => {
                        ui.label("Branch name:");
                        field(ui, &mut s.text, "feature/from-stash");
                        ui.label(
                            RichText::new(
                                "A new branch at the commit the stash was made on, checked out, with the stash applied (and dropped if that works).",
                            )
                            .small()
                            .color(p.faint),
                        );
                        let taken = locals.iter().any(|b| b == s.text.trim());
                        if taken {
                            ui.label(RichText::new("A branch with that name exists").color(p.orange));
                        }
                        valid_branch_name(&s.text) && !taken
                    }
                    SmallKind::Prompt(a, vars) => {
                        ui.label("Value for $PROMPT:");
                        field(ui, &mut s.text, "");
                        let mut v = vars.clone();
                        v.prompt = Some(s.text.clone());
                        ui.add_space(4.0);
                        ui.label(RichText::new("Runs:").small().color(p.faint));
                        match preview(a, &v) {
                            Ok(cmd) => {
                                ui.label(RichText::new(cmd).monospace().size(11.5));
                                true
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).color(p.red));
                                false
                            }
                        }
                    }
                    SmallKind::Confirm(a, vars) => {
                        ui.label("Run this command?");
                        ui.add_space(4.0);
                        match preview(a, vars) {
                            Ok(cmd) => {
                                ui.label(RichText::new(cmd).monospace().size(11.5));
                                true
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).color(p.red));
                                false
                            }
                        }
                    }
                };
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let label = match &s.kind {
                        SmallKind::RenameStash { .. } => "Rename",
                        SmallKind::StashBranch { .. } => "Create branch",
                        _ => "Run",
                    };
                    if theme::primary_button(ui, label, ok).clicked() || (ok && enter) {
                        ok_clicked = true;
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0))).clicked()
                        || esc
                    {
                        close = true;
                    }
                });
            });
        if !open || close {
            self.wc.small = None;
            return;
        }
        if !ok_clicked {
            return;
        }
        let Some(s) = self.wc.small.take() else {
            return;
        };
        let text = s.text.trim().to_string();
        match s.kind {
            SmallKind::RenameStash { index, oid, branch } => self.wc_enqueue(
                &s.repo,
                WcOp::StashRename {
                    index,
                    oid,
                    message: stash::compose_message(branch.as_deref(), &text),
                },
                true,
            ),
            SmallKind::StashBranch { index, oid } => self.wc_enqueue(
                &s.repo,
                WcOp::StashBranch {
                    index,
                    oid,
                    branch: text,
                },
                true,
            ),
            SmallKind::Prompt(a, mut vars) => {
                vars.prompt = Some(s.text.clone());
                self.wc_run_custom(&a, &vars, &s.repo, ctx);
            }
            SmallKind::Confirm(a, vars) => self.wc_run_custom(&a, &vars, &s.repo, ctx),
        }
    }

    fn wc_apply_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.wc.apply else {
            return;
        };
        if let Some((mode, rx)) = &w.check {
            if let Ok(out) = rx.try_recv() {
                w.result = Some((*mode, out));
                w.check = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        let mut open = true;
        let mut close = false;
        let mut run: Option<Op> = None;
        let name = w
            .file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        egui::Window::new("Apply patch")
            .id(egui::Id::unique("wc_apply_patch"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let p = pal(ui);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).strong().color(p.text_strong));
                    ui.label(
                        RichText::new(w.file.parent().map(|d| d.display().to_string()).unwrap_or_default())
                            .small()
                            .color(p.faint),
                    );
                });
                let s = &w.summary;
                let (add, del): (usize, usize) =
                    s.files.iter().fold((0, 0), |a, f| (a.0 + f.added, a.1 + f.removed));
                ui.label(
                    RichText::new(format!(
                        "{} file(s) · +{add} −{del}{}",
                        s.files.len(),
                        if s.commits > 0 {
                            format!(" · {} commit(s)", s.commits)
                        } else {
                            String::new()
                        }
                    ))
                    .color(p.subtext),
                );
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(p.crust)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .id_salt("wc_apply_files")
                            .max_height(180.0)
                            .show_rows(ui, 18.0, s.files.len(), |ui, range| {
                                for f in &s.files[range] {
                                    ui.horizontal(|ui| {
                                        ui.set_height(18.0);
                                        ui.label(RichText::new(format!("+{}", f.added)).monospace().size(11.5).color(p.green));
                                        ui.label(RichText::new(format!("−{}", f.removed)).monospace().size(11.5).color(p.red));
                                        ui.label(RichText::new(&f.path).monospace().size(11.5).color(p.text));
                                        if !f.what.is_empty() {
                                            ui.label(RichText::new(f.what).small().color(p.faint));
                                        }
                                    });
                                }
                            });
                    });
                if !s.subjects.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Commits:").small().color(p.faint));
                    for subj in s.subjects.iter().take(8) {
                        ui.label(RichText::new(format!("• {subj}")).small());
                    }
                    if s.subjects.len() > 8 {
                        ui.label(RichText::new(format!("… and {} more", s.subjects.len() - 8)).small().color(p.faint));
                    }
                }
                ui.add_space(8.0);
                let mbox = s.commits > 0;
                let before = w.mode;
                let options: &[&str] = if mbox {
                    &["Working copy", "Index (staged)", "As commits (git am)"]
                } else {
                    &["Working copy", "Index (staged)"]
                };
                theme::segmented(ui, options, &mut w.mode);
                let hint = match w.mode {
                    0 => "git apply — changes land in your working copy, unstaged.",
                    1 => "git apply --cached — changes are staged; your working files stay as they are.",
                    _ => "git am — each mail becomes a commit with its author and message.",
                };
                ui.label(RichText::new(hint).small().color(p.faint));
                if w.mode == 2 {
                    ui.checkbox(&mut w.three_way, "Fall back to a 3-way merge (--3way)")
                        .on_hover_text("When a patch doesn't apply cleanly, merge it and stop on conflicts instead of failing");
                }
                if w.mode != before {
                    w.result = None;
                    start_check(w, ui.ctx());
                }
                ui.add_space(6.0);
                let checked = w.result.as_ref().filter(|(m, _)| *m == w.mode).map(|(_, o)| o);
                let can = match (checked, w.check.is_some()) {
                    (_, true) | (None, _) => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0));
                            ui.label(RichText::new("Checking that it applies…").small().color(p.faint));
                        });
                        false
                    }
                    (Some(o), _) if o.ok => {
                        ui.label(RichText::new("✔ Applies cleanly").color(p.green));
                        true
                    }
                    (Some(o), _) => {
                        let am = w.mode == 2;
                        ui.label(
                            RichText::new(if am {
                                "⚠ It doesn't apply cleanly as one patch — git am may still apply it commit by commit (or stop on conflicts):"
                            } else {
                                "✖ The patch doesn't apply:"
                            })
                            .color(if am { p.orange } else { p.red }),
                        );
                        egui::ScrollArea::vertical().id_salt("wc_apply_err").max_height(120.0).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(o.text.trim()).monospace().size(11.5).color(p.text)).selectable(true));
                        });
                        am
                    }
                };
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Apply", can).clicked() {
                        run = Some(match w.mode {
                            2 => Op::Wc(WcOp::Am {
                                file: w.file.display().to_string(),
                                three_way: w.three_way,
                            }),
                            m => Op::ApplyPatch {
                                patch: w.bytes.clone(),
                                cached: m == 1,
                                reverse: false,
                                zero_context: false,
                                label: format!("Apply {name}"),
                            },
                        });
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0))).clicked() {
                        close = true;
                    }
                });
            });
        if !open || close || run.is_some() {
            let repo = w.repo.clone();
            self.wc.apply = None;
            if let Some(op) = run {
                let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                self.enqueue(tab_id, repo, JobKind::Op(op));
            }
        }
    }

    fn wc_create_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.wc.create else {
            return;
        };
        let mut open = true;
        let mut close = false;
        let mut go = false;
        egui::Window::new("Create patch")
            .id(egui::Id::unique("wc_create_patch"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                let p = pal(ui);
                ui.label(RichText::new(&w.label).strong().color(p.text_strong));
                if w.newer.len() > 1 {
                    ui.radio_value(&mut w.range, false, "Only this commit");
                    ui.radio_value(
                        &mut w.range,
                        true,
                        format!("This commit and the newer ones up to HEAD ({} commits)", w.newer.len()),
                    );
                }
                ui.add_space(6.0);
                ui.label("Save into folder:");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut w.dir).desired_width(320.0));
                    if ui.button("Browse…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_directory(&w.dir).pick_folder() {
                            w.dir = d.display().to_string();
                        }
                    }
                });
                ui.label(
                    RichText::new("git format-patch: one numbered .patch file per commit (apply them with git am / Apply patch…).")
                        .small()
                        .color(p.faint),
                );
                let ok = Path::new(w.dir.trim()).is_dir();
                if !ok {
                    ui.label(RichText::new("Pick an existing folder").color(p.orange));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Create patch", ok).clicked() {
                        go = true;
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0))).clicked() {
                        close = true;
                    }
                });
            });
        if !open || close {
            self.wc.create = None;
            return;
        }
        if !go {
            return;
        }
        let Some(w) = self.wc.create.take() else {
            return;
        };
        let shas = if w.range {
            w.newer.clone()
        } else {
            w.shas.clone()
        };
        let runs = match git2::Repository::open(&w.repo) {
            Ok(r) => patch::format_patch_runs(&r, &shas, false),
            Err(e) => return self.notify(e.message().to_string(), false),
        };
        let dir = w.dir.trim().to_string();
        self.wc.saved.patch_dir = Some(dir.clone());
        self.wc_enqueue(
            &w.repo,
            WcOp::FormatPatch {
                dir,
                runs,
                count: shas.len(),
            },
            false,
        );
    }

    fn wc_templates_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.wc.templates else {
            return;
        };
        let mut open = true;
        let mut close = false;
        let mut go = false;
        egui::Window::new("Add .gitignore template")
            .id(egui::Id::unique("wc_ignore_templates"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                let p = pal(ui);
                ui.label(
                    RichText::new(
                        "Pick what the project uses — lines already in .gitignore are skipped.",
                    )
                    .color(p.subtext),
                );
                ui.add_space(4.0);
                egui::Grid::new("wc_tpl_grid")
                    .num_columns(2)
                    .spacing([24.0, 4.0])
                    .show(ui, |ui| {
                        for (i, (name, _)) in ignore::TEMPLATES.iter().enumerate() {
                            ui.checkbox(&mut w.picked[i], *name);
                            if i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                let names: Vec<&str> = ignore::TEMPLATES
                    .iter()
                    .zip(&w.picked)
                    .filter(|(_, on)| **on)
                    .map(|(t, _)| t.0)
                    .collect();
                let (_, added) = ignore::merge(&w.existing, &ignore::template_lines(&names));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(if names.is_empty() {
                        "Nothing picked".to_string()
                    } else if added.is_empty() {
                        ".gitignore already has all of these".to_string()
                    } else {
                        format!("Adds {} new line(s) to .gitignore", added.len())
                    })
                    .small()
                    .color(p.faint),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Add to .gitignore", !added.is_empty()).clicked() {
                        go = true;
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        if !open || close {
            self.wc.templates = None;
            return;
        }
        if !go {
            return;
        }
        let Some(w) = self.wc.templates.take() else {
            return;
        };
        let names: Vec<&str> = ignore::TEMPLATES
            .iter()
            .zip(&w.picked)
            .filter(|(_, on)| **on)
            .map(|(t, _)| t.0)
            .collect();
        let label = format!("Add .gitignore template ({})", names.join(", "));
        self.wc_enqueue(
            &w.repo,
            WcOp::Ignore {
                exclude: false,
                lines: ignore::template_lines(&names),
                untrack: Vec::new(),
                label,
            },
            true,
        );
    }

    fn wc_template_edit_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.wc.template_edit else {
            return;
        };
        let mut open = true;
        let mut close = false;
        let mut save: Option<String> = None;
        let name = w
            .repo
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        egui::Window::new(format!("Commit message template — {name}"))
            .id(egui::Id::unique("wc_template_edit"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([520.0, 320.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let p = pal(ui);
                ui.label(
                    RichText::new("Fills the commit box when it's empty. Lines starting with # are hints — they're taken out when you commit.")
                        .small()
                        .color(p.subtext),
                );
                if w.git_template.is_some() {
                    ui.label(
                        RichText::new("git's commit.template is set; a template saved here is used instead in FoxLayers.")
                            .small()
                            .color(p.faint),
                    );
                }
                ui.add(
                    egui::TextEdit::multiline(&mut w.text)
                        .code_editor()
                        .hint_text("feat: \n\n# Why is this change needed?\n# Ticket: ")
                        .desired_width(f32::INFINITY)
                        .desired_rows(10),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, "Save for this repository", true).clicked() {
                        save = Some(w.text.clone());
                    }
                    if ui.button("Remove").on_hover_text("Use git's commit.template (if any)").clicked() {
                        save = Some(String::new());
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if let Some(text) = save {
            let repo = w.repo.clone();
            self.wc.saved.templates.retain(|(p, _)| *p != repo);
            if !text.trim().is_empty() {
                self.wc.saved.templates.push((repo, text));
            }
            close = true;
        }
        if !open || close {
            self.wc.template_edit = None;
        }
    }

    // ------------------------------------------------------------------ settings

    /// Settings → CUSTOM ACTIONS.
    pub(super) fn wc_settings(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        ui.add_space(8.0);
        let r = ui.label(
            RichText::new("CUSTOM ACTIONS")
                .small()
                .strong()
                .color(p.faint),
        );
        if std::mem::take(&mut self.wc.scroll_to_actions) {
            r.scroll_to_me(Some(egui::Align::Min));
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new("Your own commands in the commit / file / branch menus, the Repository menu and the palette.")
                .small()
                .color(p.subtext),
        );
        let mut edit: Option<usize> = None;
        let mut remove: Option<usize> = None;
        for (i, a) in self.wc.saved.actions.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&a.name).strong().color(p.text_strong));
                ui.label(RichText::new(a.places_text()).small().color(p.faint));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.wc.confirm_remove == Some(i) {
                        if ui.button(RichText::new("Remove").color(p.red)).clicked() {
                            remove = Some(i);
                        }
                        if ui.small_button("Keep").clicked() {
                            self.wc.confirm_remove = None;
                        }
                    } else {
                        if ui.small_button("🗑").on_hover_text("Remove…").clicked() {
                            self.wc.confirm_remove = Some(i);
                        }
                        if ui.small_button("✏").on_hover_text("Edit").clicked() {
                            edit = Some(i);
                        }
                    }
                });
            });
        }
        if let Some(path) = self.wc_active_path() {
            self.wc.team.refresh(&path);
        }
        for a in &self.wc.team.actions {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&a.name).color(p.text));
                ui.label(
                    RichText::new(format!("{} · from .foxgit.yml", a.places_text()))
                        .small()
                        .color(p.faint),
                );
            });
        }
        if let Some(e) = &self.wc.team.error {
            ui.label(RichText::new(format!("⚠ {e}")).small().color(p.orange));
        }
        if let Some(i) = remove {
            self.wc.saved.actions.remove(i);
            self.wc.confirm_remove = None;
            self.wc.editing = None;
        }
        if let Some(i) = edit {
            self.wc.editing = Some((Some(i), self.wc.saved.actions[i].clone()));
        }
        if self.wc.editing.is_none() && ui.button("✚ New action").clicked() {
            self.wc.editing = Some((None, CustomAction::default()));
        }
        let mut done: Option<bool> = None;
        if let Some((idx, a)) = &mut self.wc.editing {
            egui::Frame::new()
                .fill(p.crust)
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::Grid::new("wc_action_grid")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Name");
                            ui.add(
                                egui::TextEdit::singleline(&mut a.name)
                                    .hint_text("Open in browser")
                                    .desired_width(280.0),
                            );
                            ui.end_row();
                            ui.label("Command");
                            ui.add(
                                egui::TextEdit::multiline(&mut a.command)
                                    .code_editor()
                                    .hint_text("gh pr view --web $BRANCH")
                                    .desired_rows(2)
                                    .desired_width(280.0),
                            );
                            ui.end_row();
                            ui.label("Show in");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut a.commit_menu, "Commit menu");
                                    ui.checkbox(&mut a.file_menu, "File menu");
                                    ui.checkbox(&mut a.branch_menu, "Branch menu");
                                });
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut a.repo_menu, "Repository menu");
                                    ui.checkbox(&mut a.palette, "Command palette");
                                });
                            });
                            ui.end_row();
                            ui.label("Output");
                            ui.vertical(|ui| {
                                ui.radio_value(
                                    &mut a.terminal,
                                    false,
                                    "Git console (background job)",
                                );
                                ui.radio_value(&mut a.terminal, true, "Terminal (Run panel)");
                            });
                            ui.end_row();
                            ui.label("");
                            ui.vertical(|ui| {
                                ui.checkbox(&mut a.confirm, "Ask for confirmation first");
                                ui.add_enabled(
                                    !a.terminal,
                                    egui::Checkbox::new(&mut a.refresh, "Refresh after it ran"),
                                );
                            });
                            ui.end_row();
                        });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Variables (replaced by quoted values):")
                            .small()
                            .color(p.faint),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for (v, desc) in cact::VARIABLES {
                            ui.label(
                                RichText::new(*v)
                                    .monospace()
                                    .size(11.0)
                                    .color(p.accent_hover),
                            )
                            .on_hover_text(*desc);
                        }
                    });
                    let name_taken = self
                        .wc
                        .saved
                        .actions
                        .iter()
                        .enumerate()
                        .any(|(i, o)| Some(i) != *idx && o.name.trim() == a.name.trim());
                    if let Some(note) = a.fit_note() {
                        ui.label(RichText::new(note).small().color(p.orange));
                    }
                    if name_taken {
                        ui.label(RichText::new("Another action has this name").color(p.orange));
                    }
                    let ok =
                        !a.name.trim().is_empty() && !a.command.trim().is_empty() && !name_taken;
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if theme::primary_button(ui, "Save action", ok).clicked() {
                            done = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            done = Some(false);
                        }
                    });
                });
        }
        match done {
            Some(true) => {
                if let Some((idx, mut a)) = self.wc.editing.take() {
                    a.name = a.name.trim().to_string();
                    match idx {
                        Some(i) if i < self.wc.saved.actions.len() => self.wc.saved.actions[i] = a,
                        _ => self.wc.saved.actions.push(a),
                    }
                }
            }
            Some(false) => self.wc.editing = None,
            None => {}
        }
    }

    // ------------------------------------------------------------------ demo

    /// Dev only: `FOXGIT_DEMO` states of this package. Returns whether `k` was one of them.
    #[cfg(debug_assertions)]
    pub(super) fn wc_demo(&mut self, k: &str, arg: &str, ctx: &egui::Context) -> bool {
        let i = self.active;
        match k {
            "stash" => self.wc_action(WcAction::StashDialog, ctx),
            "stashview" => {
                let n: usize = arg.parse().unwrap_or(0);
                if let Some(s) = self.tabs[i].refs.stashes.get(n) {
                    let oid = s.oid;
                    stash::show(&mut self.tabs[i], oid);
                }
            }
            "stashrename" | "stashbranch" => {
                if let Some(s) = self.tabs[i].refs.stashes.first().cloned() {
                    let oid = s.oid.to_string();
                    self.wc_action(
                        if k == "stashrename" {
                            WcAction::StashRename {
                                index: 0,
                                oid,
                                message: s.message,
                            }
                        } else {
                            WcAction::StashBranch { index: 0, oid }
                        },
                        ctx,
                    );
                }
            }
            "ignoretpl" => self.wc_action(WcAction::IgnoreTemplates, ctx),
            "gitignore" => self.wc_action(WcAction::EditGitignore, ctx),
            "applypatch" => {
                let repo = self.tabs[i].path.clone();
                self.wc_open_apply(&repo, Path::new(arg), ctx);
            }
            "createpatch" => {
                let rev = if arg.is_empty() { "HEAD~1" } else { arg };
                let sha = self.tabs[i]
                    .repo
                    .repo
                    .revparse_single(rev)
                    .map(|o| o.id().to_string());
                if let Ok(sha) = sha {
                    self.wc_action(WcAction::CreatePatch(vec![sha]), ctx);
                }
            }
            "customactions" | "actionprompt" => {
                if self.wc.saved.actions.is_empty() {
                    self.wc.saved.actions = demo_actions();
                }
                if k == "customactions" {
                    self.settings.open = true;
                    self.wc.scroll_to_actions = true;
                    self.wc.editing = Some((Some(0), self.wc.saved.actions[0].clone()));
                } else {
                    let head = self.tabs[i].refs.head_oid.map(|o| o.to_string());
                    let target = Target {
                        sha: head,
                        ..Default::default()
                    };
                    self.wc_start_custom("Tag release", target, ctx);
                    if let Some(s) = &mut self.wc.small {
                        s.text = "v1.4.0 \"spring\"".into();
                    }
                }
            }
            "commitx" => {
                let t = &mut self.tabs[i];
                t.view = View::FileStatus;
                t.wc.commit.conventional = Some(true);
                t.wc.commit.opts.signoff = true;
                t.wc.commit.opts.no_verify = true;
                t.commit_msg = "feat(cart)!: drop the legacy checkout\n\nCo-authored-by: Mali Chai <mali@example.com>\n".into();
            }
            _ => return false,
        }
        true
    }
}

#[cfg(debug_assertions)]
fn demo_actions() -> Vec<CustomAction> {
    vec![
        CustomAction {
            name: "Open PR in browser".into(),
            command: "gh pr view --web $BRANCH".into(),
            branch_menu: true,
            ..Default::default()
        },
        CustomAction {
            name: "Tag release".into(),
            command: "git tag -a $PROMPT -m $PROMPT $SHA".into(),
            commit_menu: true,
            repo_menu: false,
            confirm: true,
            ..Default::default()
        },
        CustomAction {
            name: "Lint files".into(),
            command: "npx eslint $FILES".into(),
            file_menu: true,
            repo_menu: false,
            terminal: true,
            ..Default::default()
        },
    ]
}

/// Start `git apply --check` for the window's mode on a thread.
fn start_check(w: &mut ApplyWin, ctx: &egui::Context) {
    let (tx, rx) = channel();
    let (repo, bytes, mode) = (w.repo.clone(), w.bytes.clone(), w.mode);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut args: Vec<String> = ["apply", "--check", "--recount", "--whitespace=nowarn"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        if mode == 1 {
            args.push("--cached".into());
        }
        args.push("-".into());
        let out = crate::git::run_git(&repo, &args, Some(&bytes));
        let _ = tx.send(out);
        ctx.request_repaint();
    });
    w.check = Some((mode, rx));
}

#[cfg(test)]
mod tests {
    use super::valid_branch_name;

    #[test]
    fn branch_names() {
        assert!(valid_branch_name("feature/from-stash"));
        assert!(valid_branch_name("ฟีเจอร์"));
        for bad in [
            "", "a b", "-x", "a..b", "x.lock", "a/", "a~1", "a:b", "x@{1}",
        ] {
            assert!(!valid_branch_name(bad), "{bad}");
        }
    }
}
