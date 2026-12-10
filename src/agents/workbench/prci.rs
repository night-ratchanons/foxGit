//! The inspector's PR & CI tab: the chat's branch on GitHub — pushed or not, its pull request
//! (or Push & open a PR), and the checks CI ran on it, with Fix the failing checks (the
//! failing runs go into the message box for the agent). The app reads all of it
//! (`workbench::set_chat_git`); nothing here goes to the network.

use super::model::{self, CheckLight};
use super::{chat_git, Cx, Look};
use crate::agents::Task;
use eframe::egui;
use egui::{Margin, RichText};

pub(super) fn show(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let p = lk.p;
    let g = chat_git(ui.ctx());
    let here = t.worktree == t.repo;
    egui::ScrollArea::vertical()
        .id_salt(("agent_wb_prci", t.id))
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let heading = |ui: &mut egui::Ui, text: &str| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(text).size(11.0).strong().color(p.faint));
                    };
                    if !g.github {
                        ui.label(
                            RichText::new(
                                "This project has no GitHub remote (or no GitHub account is connected) — pull requests and CI show here once it does.",
                            )
                            .size(12.5)
                            .color(p.subtext),
                        );
                        return;
                    }
                    // ---- the branch
                    heading(ui, "BRANCH");
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("{} {}", crate::theme::BRANCH, t.branch))
                                .monospace()
                                .size(12.0)
                                .color(p.text),
                        );
                        let (txt, c) = if g.pushed {
                            ("on GitHub", p.green)
                        } else {
                            ("not pushed yet", p.faint)
                        };
                        ui.label(RichText::new(txt).size(12.0).color(c));
                    });
                    // ---- the pull request
                    heading(ui, "PULL REQUEST");
                    match &g.pr {
                        Some(pr) => {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("#{}", pr.number))
                                        .size(13.0)
                                        .color(p.faint),
                                );
                                ui.label(RichText::new(&pr.title).size(13.0).color(p.text_strong));
                                if pr.draft {
                                    crate::theme::status_chip(ui, "Draft", p.subtext);
                                }
                            });
                            if ui.button("Open on GitHub ↗").clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(pr.url.clone()));
                            }
                        }
                        None => {
                            ui.label(
                                RichText::new(if here {
                                    "It works right in the project's folder — open pull requests from Git."
                                } else {
                                    "No pull request for this branch yet."
                                })
                                .size(12.5)
                                .color(p.subtext),
                            );
                            let busy = t.runner.is_some();
                            if !here {
                                let label = if g.pushed {
                                    "Open a pull request…"
                                } else {
                                    "Push & open a pull request…"
                                };
                                if ui
                                    .add_enabled(!busy, egui::Button::new(label))
                                    .on_disabled_hover_text("Once the agent isn't working")
                                    .clicked()
                                {
                                    if let Some(a) = t.push_action() {
                                        cx.out.push(a);
                                    }
                                }
                            }
                        }
                    }
                    // ---- CI
                    heading(ui, "CI");
                    match &g.checks {
                        None if !g.pushed => {
                            ui.label(
                                RichText::new("CI runs once the branch is pushed.")
                                    .size(12.5)
                                    .color(p.subtext),
                            );
                        }
                        None => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0));
                                ui.label(RichText::new("Reading the checks…").size(12.5).color(p.faint));
                            });
                        }
                        Some(v) if v.is_empty() => {
                            ui.label(
                                RichText::new("No checks on this commit.")
                                    .size(12.5)
                                    .color(p.subtext),
                            );
                        }
                        Some(v) => {
                            if let Some(sha) = &g.sha {
                                ui.label(
                                    RichText::new(format!("on {}", &sha[..sha.len().min(7)]))
                                        .monospace()
                                        .size(11.0)
                                        .color(p.faint),
                                );
                            }
                            for c in v {
                                let (mark, color) = match c.light {
                                    CheckLight::Running => ("●", p.yellow),
                                    CheckLight::Passed => ("✓", p.green),
                                    CheckLight::Failed => ("✗", p.red),
                                    CheckLight::Skipped => ("–", p.faint),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(mark).color(color));
                                    let r = ui.add(
                                        egui::Label::new(
                                            RichText::new(&c.name).size(12.5).color(p.text),
                                        )
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    );
                                    if let Some(u) = &c.url {
                                        if r.on_hover_text(u.as_str())
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            ui.ctx().open_url(egui::OpenUrl::new_tab(u.clone()));
                                        }
                                    }
                                });
                            }
                            let failed: Vec<&model::CheckBrief> =
                                v.iter().filter(|c| c.light == CheckLight::Failed).collect();
                            if !failed.is_empty() {
                                ui.add_space(4.0);
                                if ui
                                    .button("✨ Fix the failing checks")
                                    .on_hover_text("Put the failing runs in the message box for the agent")
                                    .clicked()
                                {
                                    let text = model::fix_checks_text(&t.branch, &failed);
                                    if !t.input.is_empty() && !t.input.ends_with('\n') {
                                        t.input.push('\n');
                                    }
                                    t.input.push_str(&text);
                                    t.x.wb.focus_input = true;
                                }
                            }
                        }
                    }
                });
        });
}
