//! Home → Needs you / Working / Ready for review / Board: the agent chats of every project,
//! one column per group (or one group as a grid of cards). Click a card to open the chat.

use super::model;
use crate::agents::overview::{Group, Ws};
use crate::shell::model as sm;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};
use std::path::PathBuf;

/// A project's look on the cards: (path, name, colour).
pub type ProjectLook = (PathBuf, String, Color32);

const CARD_H: f32 = 74.0;

/// The page. `only` = one group, None = every group as columns. Returns the chat to open.
pub fn page(
    ui: &mut egui::Ui,
    ws: &[Ws],
    only: Option<Group>,
    looks: &[ProjectLook],
) -> Option<(PathBuf, u64)> {
    let p = pal(ui);
    let mut open = None;
    egui::CentralPanel::default()
        .frame(theme::panel(p.base, 22, 16))
        .show(ui, |ui| {
            let (title, tip) = match only {
                Some(Group::NeedsYou) => (
                    "Needs you",
                    "Chats waiting for your answer, a permission, or stopped",
                ),
                Some(Group::Working) => ("Working", "Agents at work right now"),
                Some(Group::Ready) => (
                    "Ready for review",
                    "Finished with changes — review, merge or open a PR",
                ),
                _ => (
                    "Inbox",
                    "Every agent chat of every project — what needs you comes first",
                ),
            };
            ui.label(
                RichText::new(title)
                    .size(20.0)
                    .strong()
                    .color(p.text_strong),
            );
            ui.label(RichText::new(tip).color(p.subtext));
            ui.add_space(12.0);
            let groups: Vec<Group> = match only {
                Some(g) => vec![g],
                None => vec![Group::NeedsYou, Group::Working, Group::Ready, Group::Idle],
            };
            egui::ScrollArea::vertical()
                .id_salt("nav_board")
                .auto_shrink(false)
                .show(ui, |ui| {
                    if only.is_some() {
                        let list: Vec<&Ws> = ws.iter().filter(|w| Some(w.group) == only).collect();
                        if list.is_empty() {
                            ui.add_space(20.0);
                            ui.label(RichText::new("Nothing here right now.").color(p.faint));
                        }
                        let cols =
                            ((ui.available_width() + 12.0) / 332.0).floor().max(1.0) as usize;
                        let w = (ui.available_width() - 12.0 * (cols - 1) as f32) / cols as f32;
                        for chunk in list.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                for c in chunk {
                                    if card(ui, c, w, looks).clicked() {
                                        open = Some((c.repo.clone(), c.id));
                                    }
                                }
                            });
                            ui.add_space(8.0);
                        }
                        return;
                    }
                    let gap = 12.0;
                    let col_w = ((ui.available_width() - gap * 3.0) / 4.0).max(200.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for g in groups {
                            let list: Vec<&Ws> = ws.iter().filter(|w| w.group == g).collect();
                            ui.allocate_ui_with_layout(
                                vec2(col_w, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(col_w);
                                    let (name, color) = match g {
                                        Group::NeedsYou => ("NEEDS YOU", p.yellow),
                                        Group::Working => ("WORKING", p.accent_hover),
                                        Group::Ready => ("READY FOR REVIEW", p.accent_hover),
                                        _ => ("IDLE", p.faint),
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(name).small().strong().color(color));
                                        ui.label(
                                            RichText::new(list.len().to_string())
                                                .small()
                                                .color(p.faint),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    for c in list {
                                        if card(ui, c, col_w, looks).clicked() {
                                            open = Some((c.repo.clone(), c.id));
                                        }
                                        ui.add_space(6.0);
                                    }
                                },
                            );
                        }
                    });
                });
        });
    open
}

/// One chat: project square + name, title, where it stands.
fn card(ui: &mut egui::Ui, w: &Ws, width: f32, looks: &[ProjectLook]) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, CARD_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        10.0,
        if resp.hovered() { p.surface0 } else { p.mantle },
        Stroke::new(
            1.0,
            if resp.hovered() {
                p.border_strong
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    let (name, color) = looks
        .iter()
        .find(|l| sm::same(&l.0, &w.repo))
        .map(|l| (l.1.clone(), l.2))
        .unwrap_or_else(|| (sm::name_of(&w.repo), p.surface2));
    let sq = Rect::from_min_size(rect.left_top() + vec2(12.0, 11.0), vec2(18.0, 18.0));
    painter.rect_filled(sq, 5.0, model::square_color(color));
    painter.text(
        sq.center(),
        egui::Align2::CENTER_CENTER,
        model::initials(&name),
        FontId::proportional(8.5),
        Color32::WHITE,
    );
    painter.text(
        pos2(sq.right() + 7.0, sq.center().y),
        egui::Align2::LEFT_CENTER,
        &name,
        FontId::proportional(11.0),
        p.subtext,
    );
    let right = model::chat_right(w);
    let mut limit = rect.right() - 12.0;
    if !right.is_empty() {
        let c = match w.group {
            Group::NeedsYou => p.yellow,
            Group::Ready => p.accent_hover,
            _ => p.faint,
        };
        let g = painter.layout_no_wrap(right, FontId::proportional(11.0), c);
        limit -= g.size().x;
        painter.galley(pos2(limit, sq.center().y - g.size().y / 2.0), g, c);
        limit -= 8.0;
    }
    let _ = limit;
    let clip = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top()),
        pos2(rect.right() - 12.0, rect.bottom()),
    )
    .intersect(ui.clip_rect());
    super::paint_group_dot(
        ui,
        &painter,
        pos2(rect.left() + 16.0, rect.top() + 43.0),
        w.group,
        w.why.starts_with("stopped"),
    );
    let max = clip.right() - rect.left() - 28.0;
    let g = super::ellipsized(
        &painter,
        &w.title,
        FontId::proportional(13.0),
        p.text_strong,
        max,
    );
    painter.galley(
        pos2(rect.left() + 28.0, rect.top() + 43.0 - g.size().y / 2.0),
        g,
        p.text_strong,
    );
    let g = super::ellipsized(
        &painter,
        &sm::sub_text(w),
        FontId::proportional(11.0),
        p.faint,
        max,
    );
    painter.galley(
        pos2(rect.left() + 28.0, rect.top() + 61.0 - g.size().y / 2.0),
        g,
        p.faint,
    );
    resp.on_hover_text(format!("{}\n{} · from {}", w.title, w.branch, w.base))
}
