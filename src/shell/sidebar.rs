//! The WORKSPACES sidebar (Home and Workspaces): Home / Tasks / Board / Automations / Inbox,
//! then every project with its main checkout ("main (you)") and its agent chats — a spinner
//! while one works, yellow when it needs you, blue when it's ready for review, grey otherwise.

use super::model::{self, Node};
use crate::agents::overview::{Group, Ws};
use crate::theme::{self, pal};
use crate::views::{side_row, SideRow};
use eframe::egui;
use egui::{pos2, vec2, FontId, Rect, Sense, Stroke};
use std::path::{Path, PathBuf};

/// What's on screen now (highlighted in the sidebar).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum SideOn {
    #[default]
    Nothing,
    Home,
    Tasks,
    Inbox,
    Board,
    Automations,
    /// A project's main checkout (Source control).
    Main(PathBuf),
    Chat(u64),
}

pub struct SideData<'a> {
    pub nodes: &'a [Node],
    pub ws: &'a [Ws],
    /// One line per row (Home) instead of two (Workspaces).
    pub compact: bool,
    pub on: SideOn,
    /// Tasks in the connected sources, when known.
    pub tasks: Option<usize>,
    /// Pull requests waiting for your review.
    pub reviews: usize,
    pub has_repo: bool,
    /// Pinned projects (for the menu's Pin / Unpin).
    pub pinned: &'a dyn Fn(&Path) -> bool,
}

pub enum SideEvent {
    Home,
    Tasks,
    Inbox,
    Board,
    Automations,
    /// The main checkout of a project → its Source control.
    Main(PathBuf),
    Chat(PathBuf, u64),
    /// New workspace (the New chat dialog) in this project, or the current one.
    New(Option<PathBuf>),
    BoardOf(PathBuf),
    Close(PathBuf),
    Refresh(PathBuf),
    Reveal(PathBuf),
    Editor(PathBuf),
    Pin(PathBuf),
}

const PROJ_H: f32 = 26.0;

/// The second column. Returns what was clicked.
pub fn workspace_sidebar(ui: &mut egui::Ui, d: &SideData<'_>) -> Vec<SideEvent> {
    let p = pal(ui);
    let mut out = Vec::new();
    egui::Panel::left("workspaces")
        .resizable(true)
        .default_size(256.0)
        .size_range(200.0..=420.0)
        .frame(theme::panel(p.mantle, 6, 8))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    nav(ui, d, &mut out);
                    ui.add_space(10.0);
                    header(ui, &mut out);
                    if d.nodes.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("No projects open — open a folder from Home.")
                                .small()
                                .color(p.faint),
                        );
                    }
                    for n in d.nodes {
                        project(ui, d, n, &mut out);
                    }
                    ui.add_space(10.0);
                    if d.has_repo && new_button(ui).clicked() {
                        out.push(SideEvent::New(None));
                    }
                    ui.add_space(12.0);
                });
        });
    out
}

fn nav(ui: &mut egui::Ui, d: &SideData<'_>, out: &mut Vec<SideEvent>) {
    let p = pal(ui);
    // icon, label, what it shows, count, enabled, tooltip
    type Nav<'a> = (&'a str, &'a str, SideOn, Option<usize>, bool, &'a str);
    let items: [Nav; 5] = [
        (
            "⌂",
            "Home",
            SideOn::Home,
            None,
            true,
            "Start work, see every agent at a glance",
        ),
        (
            "☑",
            "Tasks",
            SideOn::Tasks,
            d.tasks.filter(|n| *n > 0),
            true,
            "GitHub, Linear and ClickUp tasks — tick some and hand them to an agent",
        ),
        (
            "▦",
            "Board",
            SideOn::Board,
            None,
            d.has_repo,
            "Every chat of the current project as a Kanban",
        ),
        (
            "⏱",
            "Automations",
            SideOn::Automations,
            None,
            d.has_repo,
            "Agent runs on a schedule",
        ),
        (
            "📥",
            "Inbox (PR reviews)",
            SideOn::Inbox,
            (d.reviews > 0).then_some(d.reviews),
            true,
            "Pull requests waiting for your review, your pull requests, assigned",
        ),
    ];
    for (icon, label, on, count, enabled, tip) in items {
        let mut row = SideRow::new(ui, icon, label);
        row.selected = d.on == on;
        row.icon_color = p.subtext;
        row.count = count;
        if !enabled {
            row.label_color = p.faint;
            row.icon_color = p.faint;
        }
        let r = side_row(ui, row);
        let r = if enabled {
            r.on_hover_text(tip)
        } else {
            r.on_hover_text(format!("{tip}\nOpen a project first"))
        };
        if r.clicked() && enabled {
            out.push(match on {
                SideOn::Home => SideEvent::Home,
                SideOn::Tasks => SideEvent::Tasks,
                SideOn::Board => SideEvent::Board,
                SideOn::Automations => SideEvent::Automations,
                _ => SideEvent::Inbox,
            });
        }
    }
}

fn header(ui: &mut egui::Ui, out: &mut Vec<SideEvent>) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let painter = ui.painter();
    let cy = rect.center().y;
    painter.text(
        pos2(rect.left() + 8.0, cy),
        egui::Align2::LEFT_CENTER,
        "WORKSPACES",
        FontId::proportional(10.5),
        p.faint,
    );
    // ✚ New workspace (with its shortcut)
    let key = super::new_workspace_shortcut();
    let plus = Rect::from_center_size(pos2(rect.right() - 12.0, cy), vec2(20.0, 18.0));
    let r = ui
        .interact(plus, egui::Id::unique("ws_new_plus"), Sense::click())
        .on_hover_text(format!("New workspace ({key})"));
    if r.hovered() {
        painter.rect_filled(plus, 5.0, p.hover);
    }
    paint_plus(
        painter,
        plus.center(),
        if r.hovered() { p.text } else { p.faint },
    );
    painter.text(
        pos2(plus.left() - 6.0, cy),
        egui::Align2::RIGHT_CENTER,
        key,
        FontId::proportional(10.5),
        p.faint,
    );
    if r.clicked() {
        out.push(SideEvent::New(None));
    }
    ui.add_space(2.0);
}

fn paint_plus(painter: &egui::Painter, c: egui::Pos2, color: egui::Color32) {
    let s = 4.5;
    painter.line_segment(
        [c - vec2(s, 0.0), c + vec2(s, 0.0)],
        Stroke::new(1.5, color),
    );
    painter.line_segment(
        [c - vec2(0.0, s), c + vec2(0.0, s)],
        Stroke::new(1.5, color),
    );
}

fn project(ui: &mut egui::Ui, d: &SideData<'_>, n: &Node, out: &mut Vec<SideEvent>) {
    let p = pal(ui);
    let path = n.project.path.clone();
    let id = egui::Id::unique(("ws_project_open", path.display().to_string()));
    let mut open = ui.ctx().data_mut(|m| *m.get_persisted_mut_or(id, true));
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), PROJ_H), Sense::click());
    let painter = ui.painter().clone();
    if resp.hovered() {
        painter.rect_filled(rect, 6.0, p.hover);
    }
    let cy = rect.center().y;
    theme::paint_caret(
        &painter,
        pos2(rect.left() + 10.0, cy),
        open,
        if resp.hovered() { p.text } else { p.faint },
    );
    let name = painter.layout_no_wrap(
        n.project.name.clone(),
        FontId::proportional(13.0),
        p.text_strong,
    );
    let nw = name.size().x;
    let x = rect.left() + 20.0;
    let clip = Rect::from_min_max(
        pos2(x, rect.top()),
        pos2(rect.right() - 30.0, rect.bottom()),
    );
    painter
        .with_clip_rect(clip)
        .galley(pos2(x, cy - name.size().y / 2.0), name, p.text_strong);
    if n.live() > 0 {
        painter.with_clip_rect(clip).text(
            pos2(x + nw + 6.0, cy),
            egui::Align2::LEFT_CENTER,
            format!("· {}", n.live()),
            FontId::proportional(11.5),
            p.faint,
        );
    }
    if n.project.active {
        painter.circle_filled(pos2(rect.right() - 10.0, cy), 3.0, p.accent);
    }
    // ✚ on hover: a workspace in this project
    let mut add = false;
    if resp.hovered() || ui.rect_contains_pointer(rect) {
        let plus = Rect::from_center_size(pos2(rect.right() - 24.0, cy), vec2(18.0, 18.0));
        let r = ui
            .interact(plus, id.with("plus"), Sense::click())
            .on_hover_text("New workspace in this project");
        if r.hovered() {
            painter.rect_filled(plus, 5.0, p.surface1);
        }
        paint_plus(&painter, plus.center(), p.subtext);
        add = r.clicked();
    }
    if add {
        out.push(SideEvent::New(Some(path.clone())));
    } else if resp.clicked() {
        open = !open;
        ui.ctx().data_mut(|m| m.insert_persisted(id, open));
    }
    resp.on_hover_text(path.display().to_string())
        .context_menu(|ui| {
            if ui.button("Source control").clicked() {
                out.push(SideEvent::Main(path.clone()));
                ui.close();
            }
            if ui.button("New workspace here…").clicked() {
                out.push(SideEvent::New(Some(path.clone())));
                ui.close();
            }
            if n.project.tab.is_some() && ui.button("Board — all its chats").clicked() {
                out.push(SideEvent::BoardOf(path.clone()));
                ui.close();
            }
            ui.separator();
            let editor = crate::desktop::editor()
                .map(|e| format!("Open in {}", e.0))
                .unwrap_or_else(|| "Open in editor".into());
            if ui.button(editor).clicked() {
                out.push(SideEvent::Editor(path.clone()));
                ui.close();
            }
            if ui.button("Show in file manager").clicked() {
                out.push(SideEvent::Reveal(path.clone()));
                ui.close();
            }
            let pinned = (d.pinned)(&path);
            if ui.button(if pinned { "Unpin" } else { "Pin" }).clicked() {
                out.push(SideEvent::Pin(path.clone()));
                ui.close();
            }
            if n.project.tab.is_some() {
                if ui.button("Refresh").clicked() {
                    out.push(SideEvent::Refresh(path.clone()));
                    ui.close();
                }
                ui.separator();
                if ui
                    .button(format!("Close project   ({})", theme::shortcut("W")))
                    .clicked()
                {
                    out.push(SideEvent::Close(path.clone()));
                    ui.close();
                }
            }
        });
    if !open {
        return;
    }
    // the main checkout
    let main_on = d.on == SideOn::Main(path.clone());
    let branch = if n.project.branch.is_empty() {
        "main checkout".to_string()
    } else {
        n.project.branch.clone()
    };
    let right = if n.project.changes > 0 {
        format!("{} ±", n.project.changes)
    } else {
        String::new()
    };
    let sub = if n.project.tab.is_some() {
        "your folder".to_string()
    } else {
        "not open — click to open".to_string()
    };
    let r = row(
        ui,
        d.compact,
        main_on,
        Indicator::Main,
        &branch,
        Some(" (you)"),
        &right,
        &sub,
    )
    .on_hover_text(format!(
        "{}\nYour own checkout — Source control (changes, history)",
        path.display()
    ));
    if r.clicked() {
        out.push(SideEvent::Main(path.clone()));
    }
    for &i in &n.chats {
        let w = &d.ws[i];
        let on = d.on == SideOn::Chat(w.id);
        let r = row(
            ui,
            d.compact,
            on,
            Indicator::Group(w.group, w.why.starts_with("stopped")),
            &w.title,
            None,
            &model::right_text(w),
            &model::sub_text(w),
        )
        .on_hover_text(format!(
            "{}\n{} · from {}\n{}",
            w.title,
            w.branch,
            w.base,
            model::sub_text(w)
        ));
        if r.clicked() {
            out.push(SideEvent::Chat(w.repo.clone(), w.id));
        }
    }
    if n.done > 0 {
        let label = format!("✔ {} merged", n.done);
        let mut r = SideRow::new(ui, "", &label);
        r.depth = 1;
        r.label_color = p.faint;
        if side_row(ui, r)
            .on_hover_text("Merged chats — on the board")
            .clicked()
        {
            out.push(SideEvent::BoardOf(path.clone()));
        }
    }
    ui.add_space(4.0);
}

enum Indicator {
    Main,
    Group(Group, bool),
}

/// A main-checkout or chat row: indicator · title (+ a faint suffix) · right text; a second
/// line with `sub` unless compact.
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    compact: bool,
    selected: bool,
    ind: Indicator,
    title: &str,
    suffix: Option<&str>,
    right: &str,
    sub: &str,
) -> egui::Response {
    let p = pal(ui);
    let h = if compact { 26.0 } else { 38.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter().clone();
    let body = Rect::from_min_max(pos2(rect.left() + 12.0, rect.top()), rect.max);
    if selected {
        painter.rect_filled(body, 7.0, p.selection);
        painter.rect_filled(
            Rect::from_min_size(body.left_top() + vec2(0.0, 6.0), vec2(2.5, h - 12.0)),
            1.25,
            p.accent,
        );
    } else if resp.hovered() {
        painter.rect_filled(body, 7.0, p.hover);
    }
    let top_y = if compact {
        rect.center().y
    } else {
        rect.top() + 13.0
    };
    let dot = pos2(body.left() + 13.0, top_y);
    match ind {
        Indicator::Main => {
            painter.circle_filled(dot, 4.0, p.subtext);
        }
        Indicator::Group(g, failed) => super::paint_group(ui, dot, g, failed),
    }
    let x = body.left() + 25.0;
    // right text first (the title is clipped before it)
    let mut limit = body.right() - 8.0;
    if !right.is_empty() {
        let color = match ind {
            Indicator::Group(Group::NeedsYou, _) => p.yellow,
            Indicator::Group(Group::Ready, _) => p.accent_hover,
            _ => p.faint,
        };
        let g = painter.layout_no_wrap(right.to_string(), FontId::proportional(11.0), color);
        limit -= g.size().x;
        painter.galley(pos2(limit, top_y - g.size().y / 2.0), g, color);
        limit -= 6.0;
    }
    let color = if selected { p.sel_text } else { p.text };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        title,
        0.0,
        egui::TextFormat::simple(FontId::proportional(13.0), color),
    );
    if let Some(s) = suffix {
        job.append(
            s,
            0.0,
            egui::TextFormat::simple(FontId::proportional(13.0), p.faint),
        );
    }
    let g = painter.layout_job(job);
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(limit, rect.bottom()))
        .intersect(ui.clip_rect());
    painter
        .with_clip_rect(clip)
        .galley(pos2(x, top_y - g.size().y / 2.0), g, color);
    if !compact && !sub.is_empty() {
        let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(body.right() - 8.0, rect.bottom()))
            .intersect(ui.clip_rect());
        painter.with_clip_rect(clip).text(
            pos2(x, rect.top() + 28.0),
            egui::Align2::LEFT_CENTER,
            sub,
            FontId::proportional(11.0),
            p.faint,
        );
    }
    resp
}

/// "✚ New workspace" with a dashed outline.
fn new_button(ui: &mut egui::Ui) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let painter = ui.painter();
    let r = rect.shrink2(vec2(4.0, 2.0));
    if resp.hovered() {
        painter.rect_filled(r, 8.0, p.hover);
    }
    let c = if resp.hovered() {
        p.accent
    } else {
        p.border_strong
    };
    let stroke = Stroke::new(1.0, c);
    for seg in [
        [r.left_top(), r.right_top()],
        [r.right_top(), r.right_bottom()],
        [r.right_bottom(), r.left_bottom()],
        [r.left_bottom(), r.left_top()],
    ] {
        painter.extend(egui::Shape::dashed_line(&seg, stroke, 4.0, 3.0));
    }
    painter.text(
        pos2(r.center().x, r.top() + 13.0),
        egui::Align2::CENTER_CENTER,
        format!("✚  New workspace   {}", super::new_workspace_shortcut()),
        FontId::proportional(12.5),
        if resp.hovered() { p.text } else { p.subtext },
    );
    painter.text(
        pos2(r.center().x, r.top() + 27.0),
        egui::Align2::CENTER_CENTER,
        "type a task, or open an empty chat",
        FontId::proportional(10.5),
        p.faint,
    );
    resp.on_hover_text("An agent chat in its own copy of the current project (branch + worktree)")
}
