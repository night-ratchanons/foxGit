//! A project's New chat page (what New chat / ⌘N / `+` on the tab strip open): a big message
//! box — agent, model, base branch, its own copy or right here, Plan first (`home::Composer`)
//! —, starting points from what's going on in the project (CI failing, a merge conflict,
//! uncommitted work, review requests), idea chips and the way to its tasks. More options… opens
//! the full New chat dialog with what was typed.

use super::FoxGitApp;
use crate::git::ChangeKind;
use crate::home::tasks::{Rows, TaskData};
use crate::home::{Ci, HomeData, Pickable};
use crate::inbox::Section;
use crate::look::{self, Kind};
use crate::nav::model::{Item, Place};
use crate::shell::model;
use crate::theme;
use eframe::egui;
use egui::{Color32, RichText};
use std::path::Path;

/// A starting point under the box: what's going on, and what it puts in the box.
struct Suggestion {
    icon: &'static str,
    color: Color32,
    title: String,
    detail: String,
    button: &'static str,
    text: String,
    /// Right in the project's folder (a conflict, uncommitted work), not a copy.
    here: bool,
}

impl FoxGitApp {
    pub(super) fn new_chat_page(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let i = self.active;
        let ws = self.agents.workspaces();
        let color = self.tab_colors().get(i).copied().unwrap_or(p.accent);
        let ci = self.head_ci(i);
        let reviews = self.review_requests_for(&self.tabs[i].path.clone());
        let installed = self.agents.installed_kinds();
        let signed_out = self.agents.signed_out(&ctx);
        #[allow(unused_mut)]
        let mut signed_in = self.github.login().is_some();
        #[cfg(debug_assertions)]
        {
            signed_in |= self.demo_token;
        }
        let t = &self.tabs[i];
        let path = t.path.clone();
        let name = t.name.clone();
        let head = if t.refs.head_detached {
            String::new()
        } else {
            t.refs.head_name.clone().unwrap_or_default()
        };
        let here_branch = if head.is_empty() {
            "the current commit".to_string()
        } else {
            head.clone()
        };
        let conflict = t
            .status
            .unstaged
            .iter()
            .any(|f| f.kind == ChangeKind::Conflicted);
        let changes = t.status.staged.len() + t.status.unstaged.len();
        let branches = Some((
            t.refs.locals.iter().map(|b| b.name.clone()).collect(),
            head.clone(),
        ));
        let suggestions = suggestions(&name, &here_branch, ci, conflict, changes, &reviews);
        let d = HomeData {
            ws: &ws,
            cards: Vec::new(),
            pickable: vec![Pickable {
                path: path.clone(),
                name: name.clone(),
                open: true,
                color,
            }],
            branches,
            installed,
            signed_out,
            last_kind: self.agents.last_kind,
            last_models: &self.agents.last_models,
            last_mode: self.agents.last_mode,
            usage: &self.usage.snap,
            autos: Vec::new(),
            ci: Vec::new(),
            reviews: Vec::new(),
            signed_in,
            tasks: TaskData {
                github: Rows::Loading,
                linear: Rows::Loading,
                clickup: None,
            },
            clickup_connected: false,
            repos: Vec::new(),
            here_busy: self.agents.here_working(),
        };
        let here = self.navui.new_chat.here_for(&path);
        let mut out = Vec::new();
        let mut fill: Option<(String, bool)> = None;
        let mut more = false;
        let mut tasks = false;
        let composer = &mut self.navui.new_chat;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.base))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("new_chat_page")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let w = (avail - 48.0).clamp(320.0, 860.0);
                        let pad = ((avail - w) / 2.0).max(0.0).floor();
                        ui.horizontal_top(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_width(w);
                                ui.add_space(44.0);
                                let lead = if here {
                                    format!("Right in {name}'s folder, on {here_branch} — or untick Current branch for a copy on a new branch.")
                                } else {
                                    format!("In its own copy of {name}, on a new branch — or tick Current branch to work on {here_branch}.")
                                };
                                look::page_header(
                                    ui,
                                    &format!("New chat · {name}"),
                                    "What should we work on?",
                                    &lead,
                                    |ui| {
                                        if look::button(ui, "sliders", "More options…", Kind::Secondary, true, true)
                                            .on_hover_text("The full New chat dialog: profiles, several agents at once, terminal setup …")
                                            .clicked()
                                        {
                                            more = true;
                                        }
                                    },
                                );
                                ui.add_space(14.0);
                                // the box (its idea chips under Start)
                                look::card(ui, |ui| composer.ui(ui, &d, &mut out));
                                // what's going on
                                if !suggestions.is_empty() {
                                    ui.add_space(26.0);
                                    look::section_label(ui, "Start from what's going on");
                                    ui.add_space(8.0);
                                    for s in &suggestions {
                                        if suggestion_row(ui, s) {
                                            fill = Some((s.text.clone(), s.here));
                                        }
                                        ui.add_space(6.0);
                                    }
                                }
                                // tasks
                                ui.add_space(22.0);
                                look::section_label(ui, &format!("Tasks for {name}"));
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    if look::button(ui, "tasks", "Pick from Tasks", Kind::Secondary, true, true)
                                        .on_hover_text("ClickUp · GitHub · Linear — tick them and start, or add them to a chat")
                                        .clicked()
                                    {
                                        tasks = true;
                                    }
                                    ui.label(
                                        RichText::new("or type # in a chat's message box to hand it a task")
                                            .size(12.5)
                                            .color(p.faint),
                                    );
                                });
                                ui.add_space(40.0);
                            });
                        });
                    });
            });
        drop(d);
        if let Some((text, here)) = fill {
            let c = &mut self.navui.new_chat;
            c.fill(&text);
            c.copy = (!here).then(|| path.clone());
        }
        if more {
            let base = self.base_of(i);
            let text = std::mem::take(&mut self.navui.new_chat.text);
            self.agents.open_new(&path, &name, &base, &text);
            self.agents.set_new_here(here);
        }
        if tasks {
            self.go(Place::Project(i, Item::Tasks), &ctx);
        }
        self.apply_home_events(out, &ctx);
    }

    /// Review requests (GitHub inbox) for the pull requests of the project at `path`.
    fn review_requests_for(&mut self, path: &Path) -> Vec<(u64, String)> {
        let items: Vec<(String, u64, String)> = self
            .inbox
            .items()
            .iter()
            .filter(|it| it.section == Section::Review)
            .map(|it| (it.repo.clone(), it.number, it.title.clone()))
            .collect();
        items
            .into_iter()
            .filter(|(repo, _, _)| {
                self.github
                    .local_path(repo, &self.projects)
                    .is_some_and(|l| model::same(Path::new(&l), path))
            })
            .map(|(_, n, title)| (n, title))
            .collect()
    }
}

/// The starting points for a project (pure: what's going on → what the box gets).
fn suggestions(
    name: &str,
    branch: &str,
    ci: Option<Ci>,
    conflict: bool,
    changes: usize,
    reviews: &[(u64, String)],
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    if ci == Some(Ci::Failed) {
        out.push(Suggestion {
            icon: "x",
            color: Color32::from_rgb(214, 76, 68),
            title: format!("CI is failing on {branch}"),
            detail: "The latest GitHub Actions run of the branch failed".into(),
            button: "Fix it",
            text: format!(
                "CI is failing on {branch}. Look at the latest failed GitHub Actions run (`gh run list`, `gh run view <id> --log-failed`), find the cause and fix it. Run the same checks locally before you finish."
            ),
            here: false,
        });
    }
    if conflict {
        out.push(Suggestion {
            icon: "merge",
            color: Color32::from_rgb(214, 150, 40),
            title: format!("Merge conflict in {name}"),
            detail: "Files with conflict markers in the project's own folder".into(),
            button: "Resolve it",
            text: "There are merge conflicts in this folder. Resolve every conflicted file — keep what both sides meant — and tell me what you chose where it wasn't obvious. Don't commit.".into(),
            here: true,
        });
    } else if changes > 0 {
        let files = if changes == 1 {
            "1 uncommitted file".to_string()
        } else {
            format!("{changes} uncommitted files")
        };
        out.push(Suggestion {
            icon: "changes",
            color: Color32::from_rgb(70, 130, 200),
            title: format!("{files} on {branch}"),
            detail: "Work in progress in the project's own folder".into(),
            button: "Review them",
            text: "Review my uncommitted changes in this folder: look for bugs and missed edge cases, and suggest a commit message. Don't change any file.".into(),
            here: true,
        });
    }
    for (n, title) in reviews.iter().take(3) {
        out.push(Suggestion {
            icon: "pr",
            color: Color32::from_rgb(130, 100, 210),
            title: format!("Review requested · #{n}"),
            detail: title.clone(),
            button: "Review it",
            text: format!(
                "Review pull request #{n} (“{title}”): check it out with `gh pr checkout {n}`, read the changes and list real problems — bugs, missed edge cases, missing tests — most important first. Don't change any file."
            ),
            here: false,
        });
    }
    out
}

/// One starting point: icon · title · detail · its button. True = the button was clicked.
fn suggestion_row(ui: &mut egui::Ui, s: &Suggestion) -> bool {
    let p = theme::pal(ui);
    let mut clicked = false;
    look::card_frame(p, 12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            look::icon_tile(ui, s.icon, s.color, 30.0);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(&s.title)
                        .size(13.5)
                        .strong()
                        .color(p.text_strong),
                );
                ui.add(
                    egui::Label::new(RichText::new(&s.detail).size(12.5).color(p.subtext))
                        .truncate(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                clicked = look::button(ui, "spark", s.button, Kind::Secondary, true, true)
                    .on_hover_text("Put it in the box — you can edit it before Start")
                    .clicked();
            });
        });
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_points_follow_what_is_going_on() {
        // nothing going on: nothing to suggest
        assert!(suggestions("shop", "main", Some(Ci::Passed), false, 0, &[]).is_empty());
        // failing CI in a copy; a conflict right here (and it hides the uncommitted line)
        let s = suggestions("shop", "main", Some(Ci::Failed), true, 3, &[]);
        assert_eq!(s.len(), 2);
        assert!(s[0].title.contains("failing on main") && !s[0].here);
        assert!(s[1].title.contains("conflict") && s[1].here);
        // uncommitted work, right here
        let s = suggestions("shop", "main", None, false, 1, &[]);
        assert_eq!(s[0].title, "1 uncommitted file on main");
        assert!(s[0].here);
        // review requests: at most three
        let r: Vec<(u64, String)> = (1..=5).map(|n| (n, format!("PR {n}"))).collect();
        let s = suggestions("shop", "main", None, false, 0, &r);
        assert_eq!(s.len(), 3);
        assert!(s[0].text.contains("gh pr checkout 1"));
    }
}
