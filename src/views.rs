//! Main views: sidebar, history (commit graph) and file status (staging + commit).

use crate::app::{push_dialog_for, Action, Dialog, RepoTab, View};
use crate::branchtree;
use crate::diffview;
use crate::git::{
    ChangeKind, CommitInfo, DiffTarget, FileChange, LocalBranch, Op, RefKind, RefLabel,
    RemoteBranch,
};
use crate::graph::{GraphRow, Pos};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};

pub const LANE_COLORS: [Color32; 10] = [
    Color32::from_rgb(66, 153, 225),
    Color32::from_rgb(72, 187, 120),
    Color32::from_rgb(237, 137, 54),
    Color32::from_rgb(159, 122, 234),
    Color32::from_rgb(236, 72, 153),
    Color32::from_rgb(56, 178, 172),
    Color32::from_rgb(236, 201, 75),
    Color32::from_rgb(245, 101, 101),
    Color32::from_rgb(129, 140, 248),
    Color32::from_rgb(163, 190, 140),
];

pub fn lane_color(i: usize) -> Color32 {
    LANE_COLORS[i % LANE_COLORS.len()]
}

pub fn kind_color(p: &theme::Palette, k: ChangeKind) -> Color32 {
    match k {
        ChangeKind::Added | ChangeKind::Untracked => p.green,
        ChangeKind::Modified | ChangeKind::TypeChange => p.yellow,
        ChangeKind::Deleted => p.red,
        ChangeKind::Renamed => p.blue,
        ChangeKind::Conflicted => p.pink,
    }
}

pub fn format_time(c: &CommitInfo) -> String {
    let tz = chrono::FixedOffset::east_opt(c.offset_min * 60)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    chrono::DateTime::from_timestamp(c.time, 0)
        .map(|d| d.with_timezone(&tz).format("%d %b %Y %H:%M").to_string())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

const SIDE_ROW_H: f32 = 24.0;
const TREE_INDENT: f32 = 14.0;

/// One row of the sidebar (nav item, folder, branch, tag, stash).
pub(crate) struct SideRow<'a> {
    pub(crate) depth: usize,
    /// Reserve the disclosure column (tree rows); `caret` = Some(open) for folders.
    pub(crate) tree: bool,
    pub(crate) caret: Option<bool>,
    pub(crate) icon: &'a str,
    pub(crate) icon_color: Color32,
    pub(crate) label: &'a str,
    pub(crate) label_color: Color32,
    pub(crate) selected: bool,
    /// Small monospace chips on the right (e.g. "↑2").
    pub(crate) chips: Vec<(String, Color32)>,
    /// Count pill on the right.
    pub(crate) count: Option<usize>,
}

impl<'a> SideRow<'a> {
    pub(crate) fn new(ui: &egui::Ui, icon: &'a str, label: &'a str) -> Self {
        let p = pal(ui);
        Self {
            depth: 0,
            tree: false,
            caret: None,
            icon,
            icon_color: p.subtext,
            label,
            label_color: p.text,
            selected: false,
            chips: Vec::new(),
            count: None,
        }
    }
}

pub(crate) fn side_row(ui: &mut egui::Ui, r: SideRow<'_>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), SIDE_ROW_H),
        Sense::click_and_drag(),
    );
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = pal(ui);
    let painter = ui.painter().clone();
    if r.selected {
        painter.rect_filled(rect, 6.0, p.selection);
        painter.rect_filled(
            Rect::from_min_size(
                rect.left_top() + vec2(0.0, 5.0),
                vec2(3.0, SIDE_ROW_H - 10.0),
            ),
            1.5,
            p.accent,
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, 6.0, p.hover);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0 + r.depth as f32 * TREE_INDENT;
    if r.tree {
        if let Some(open) = r.caret {
            let c = if resp.hovered() { p.text } else { p.faint };
            theme::paint_caret(&painter, pos2(x + 4.0, cy), open, c);
        }
        x += 13.0;
    }
    if !r.icon.is_empty() {
        painter.text(
            pos2(x + 7.0, cy),
            egui::Align2::CENTER_CENTER,
            r.icon,
            FontId::proportional(12.5),
            if r.selected {
                p.accent_hover
            } else {
                r.icon_color
            },
        );
        x += 21.0;
    }

    // right side: count pill, then chips
    let mut right = rect.right() - 6.0;
    if let Some(n) = r.count {
        let t = n.to_string();
        let w = theme::pill_width(&painter, &t);
        theme::paint_pill(&painter, right - w, cy, &t, p.surface1, p.subtext);
        right -= w + 6.0;
    }
    for (t, c) in r.chips.iter().rev() {
        let g = painter.layout_no_wrap(t.clone(), FontId::monospace(10.5), *c);
        right -= g.size().x;
        let gh = g.size().y;
        painter.galley(pos2(right, cy - gh / 2.0), g, *c);
        right -= 5.0;
    }

    let color = if r.selected {
        p.sel_text
    } else {
        r.label_color
    };
    let g = painter.layout_no_wrap(r.label.to_string(), FontId::proportional(13.0), color);
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right - 2.0, rect.bottom()))
        .intersect(ui.clip_rect());
    let clipped = g.size().x > clip.width();
    let gh = g.size().y;
    painter
        .with_clip_rect(clip)
        .galley(pos2(x, cy - gh / 2.0), g, color);
    if clipped && clip.width() > 12.0 {
        // fade out instead of a hard cut
        let bg = if r.selected {
            p.selection
        } else if resp.hovered() {
            p.hover
        } else {
            p.mantle
        };
        let fade = Rect::from_min_max(
            pos2(clip.right() - 14.0, rect.top()),
            pos2(clip.right(), rect.bottom()),
        );
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(fade.left_top(), theme::alpha(bg, 0.0));
        mesh.colored_vertex(fade.right_top(), bg);
        mesh.colored_vertex(fade.left_bottom(), theme::alpha(bg, 0.0));
        mesh.colored_vertex(fade.right_bottom(), bg);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        painter.add(mesh);
    }
    resp
}

/// Collapsible section header ("BRANCHES 12"). Returns whether it is open.
pub(crate) fn section(ui: &mut egui::Ui, title: &str, count: usize) -> bool {
    let id = egui::Id::unique(("sidebar_section", title));
    let mut open = ui.ctx().data_mut(|d| *d.get_persisted_mut_or(id, true));
    ui.add_space(10.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    let p = pal(ui);
    let painter = ui.painter();
    let color = if resp.hovered() { p.text } else { p.faint };
    let cy = rect.center().y;
    painter.text(
        pos2(rect.left() + 8.0, cy),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(10.5),
        color,
    );
    if resp.hovered() || !open {
        theme::paint_caret(painter, pos2(rect.right() - 10.0, cy), open, color);
    }
    if count > 0 {
        painter.text(
            pos2(rect.right() - 22.0, cy),
            egui::Align2::RIGHT_CENTER,
            count.to_string(),
            FontId::proportional(10.5),
            p.faint,
        );
    }
    if resp.clicked() {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_persisted(id, open));
    }
    ui.add_space(2.0);
    open
}

/// Open state of a tree folder, remembered per repository.
fn folder_open(ui: &egui::Ui, key: (&str, &str, &str), default: bool) -> (egui::Id, bool) {
    let id = egui::Id::unique(("branch_folder", key.0, key.1, key.2));
    let open = ui.ctx().data_mut(|d| *d.get_persisted_mut_or(id, default));
    (id, open)
}

fn folder_row(
    ui: &mut egui::Ui,
    depth: usize,
    name: &str,
    open: bool,
    count: usize,
) -> egui::Response {
    let p = pal(ui);
    let mut row = SideRow::new(ui, if open { "🗁" } else { "🗀" }, name);
    row.depth = depth;
    row.tree = true;
    row.caret = Some(open);
    row.icon_color = p.yellow;
    row.label_color = p.text;
    row.count = (!open).then_some(count);
    side_row(ui, row)
}

/// A sidebar row drawn by another module's section (worktrees …), same look as the others.
pub(crate) struct PlainRow<'a> {
    pub depth: usize,
    /// Some(open) = a folder row with a caret.
    pub caret: Option<bool>,
    pub icon: &'a str,
    pub icon_color: Color32,
    pub label: &'a str,
    pub label_color: Color32,
    pub selected: bool,
    pub chips: Vec<(String, Color32)>,
}

pub(crate) fn plain_row(ui: &mut egui::Ui, r: PlainRow<'_>) -> egui::Response {
    let mut row = SideRow::new(ui, r.icon, r.label);
    row.depth = r.depth;
    row.tree = true;
    row.caret = r.caret;
    row.icon_color = r.icon_color;
    row.label_color = r.label_color;
    row.selected = r.selected;
    row.chips = r.chips;
    side_row(ui, row)
}

/// A collapsible sidebar section header for another module ("WORKTREES 3").
pub(crate) fn plain_section(ui: &mut egui::Ui, title: &str, count: usize) -> bool {
    section(ui, title, count)
}

pub fn sidebar(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    agent_rows: &[crate::agents::RowInfo],
    actions: &mut Vec<Action>,
) {
    let p = pal(ui);
    egui::Panel::left("sidebar")
        .resizable(true)
        .default_size(250.0)
        .size_range(170.0..=480.0)
        .frame(theme::panel(p.mantle, 8, 6))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if tab.view == View::Agents {
                        agents_sidebar(ui, tab, agent_rows, actions);
                        return;
                    }

                    let locals = tab.refs.locals.clone();
                    if section(ui, "BRANCHES", locals.len()) {
                        crate::histfilter::show_all_row(ui, tab);
                        if locals.is_empty() {
                            empty_row(ui, "No branches yet");
                        }
                        let names: Vec<&str> = locals.iter().map(|b| b.name.as_str()).collect();
                        let tree = branchtree::build(&names);
                        let head = locals.iter().position(|b| b.is_head);
                        local_folder(ui, tab, &tree, 0, &locals, head, actions);
                        if locals.len() > 1 {
                            let mut row = SideRow::new(ui, "✂", "Clean up branches…");
                            row.tree = true;
                            row.icon_color = p.faint;
                            row.label_color = p.faint;
                            if side_row(ui, row)
                                .on_hover_text("Delete merged, gone and stale branches")
                                .clicked()
                            {
                                actions.push(Action::CleanupBranches);
                            }
                        }
                    }
                    crate::worktree::sidebar_section(ui, tab, actions);

                    let remotes = tab.refs.remotes.clone();
                    let names = tab.refs.remote_names.clone();
                    if section(ui, "REMOTES", names.len()) {
                        let repo_key = tab.path.display().to_string();
                        for remote in &names {
                            let rbs: Vec<&RemoteBranch> =
                                remotes.iter().filter(|r| &r.remote == remote).collect();
                            let (id, mut open) =
                                folder_open(ui, (&repo_key, "remote", remote), true);
                            let mut row = SideRow::new(ui, "☁", remote);
                            row.tree = true;
                            row.caret = Some(open);
                            row.icon_color = p.blue;
                            row.count = (!open).then_some(rbs.len());
                            let url = tab
                                .refs
                                .remote_urls
                                .get(remote)
                                .cloned()
                                .unwrap_or_default();
                            let r = side_row(ui, row).on_hover_text(if url.is_empty() {
                                remote.clone()
                            } else {
                                format!("{remote}\n{url}")
                            });
                            if r.clicked() {
                                open = !open;
                                ui.ctx().data_mut(|d| d.insert_persisted(id, open));
                            }
                            remote_menu(&r, remote, &url, actions);
                            if open {
                                let bnames: Vec<&str> =
                                    rbs.iter().map(|r| r.branch.as_str()).collect();
                                let tree = branchtree::build(&bnames);
                                remote_folder(ui, tab, &tree, 1, remote, &rbs, &locals, actions);
                            }
                        }
                        let mut row = SideRow::new(ui, "✚", "Add remote…");
                        row.tree = true;
                        row.icon_color = p.accent_hover;
                        row.label_color = p.subtext;
                        if side_row(ui, row)
                            .on_hover_text("Connect this repository to a server (GitHub, GitLab …)")
                            .clicked()
                        {
                            actions.push(Action::AddRemote);
                        }
                    }

                    let tags = tab.refs.tags.clone();
                    if section(ui, "TAGS", tags.len()) {
                        if tags.is_empty() {
                            empty_row(ui, "No tags");
                        }
                        for (name, oid) in &tags {
                            let full = format!("refs/tags/{name}");
                            let mut row = SideRow::new(ui, "🏷", name);
                            row.icon_color = p.yellow;
                            if !crate::histfilter::visible(tab, &full) {
                                (row.icon_color, row.label_color) = (p.faint, p.faint);
                            }
                            let r = side_row(ui, row);
                            let mut vis = crate::histfilter::eye(ui, &r, tab, &full);
                            if r.clicked() {
                                jump_to(tab, *oid);
                                actions.push(Action::Branch(crate::branchui::Open::TagDetails(
                                    name.clone(),
                                )));
                            }
                            r.context_menu(|ui| {
                                if ui.button("Checkout (detached)").clicked() {
                                    actions.push(Action::Run(Op::CheckoutCommit(name.clone())));
                                    ui.close();
                                }
                                if ui.button("Copy name").clicked() {
                                    ui.ctx().copy_text(name.clone());
                                    ui.close();
                                }
                                let cur = tab.refs.head_name.as_deref();
                                crate::compare::ref_menu(ui, name, Some(*oid), cur, actions);
                                crate::histfilter::ref_menu(ui, tab, &full, &mut vis);
                                crate::branchui::tag_menu(ui, tab, name, actions);
                                ui.separator();
                                if ui.button("Delete tag…").clicked() {
                                    actions.push(Action::Dialog(Dialog::Confirm {
                                        title: "Delete tag".into(),
                                        text: format!("Delete local tag '{name}'?"),
                                        op: Op::DeleteTag(name.clone()),
                                        danger: true,
                                    }));
                                    ui.close();
                                }
                            });
                            if let Some(v) = vis {
                                crate::histfilter::apply(tab, v, ui.ctx());
                            }
                        }
                    }

                    let stashes = tab.refs.stashes.clone();
                    if section(ui, "STASHES", stashes.len()) {
                        if stashes.is_empty() {
                            empty_row(ui, "No stashes");
                        }
                        for s in &stashes {
                            let mut row = SideRow::new(ui, "📦", &s.message);
                            row.icon_color = p.purple;
                            row.selected = tab.view == View::History && tab.selected_commit == Some(s.oid);
                            let r = side_row(ui, row).on_hover_text(format!(
                                "stash@{{{}}}: {}\nClick to see its files · right-click to apply / pop / rename / drop",
                                s.index, s.message
                            ));
                            if r.clicked() {
                                crate::wc::stash::show(tab, s.oid);
                            }
                            crate::wc::menus::stash_row_menu(&r, s, actions);
                        }
                    }
                    crate::submodule::sidebar_section(ui, tab, actions);
                    crate::lfs::sidebar_section(ui, tab, actions);
                    ui.add_space(12.0);
                });
            crate::branchdnd::overlay(ui, tab, actions);
        });
}

/// Where the app leaves the connected GitHub logins for [`remote_menu`] each frame.
pub fn github_logins_id() -> egui::Id {
    egui::Id::unique("github_logins")
}

// ---------------------------------------------------------------------------
// Activity rail: the leftmost zone that switches between Changes, History and Agents
// ---------------------------------------------------------------------------

pub fn activity_rail(ui: &mut egui::Ui, tab: &mut RepoTab, agent_rows: &[crate::agents::RowInfo]) {
    use crate::agents::Status;
    let p = pal(ui);
    let changes = tab.status.staged.len() + tab.status.unstaged.len();
    let waiting = agent_rows
        .iter()
        .filter(|r| matches!(r.status, Status::Idle | Status::Failed))
        .count();
    let running = agent_rows.iter().any(|r| r.status == Status::Running);
    egui::Panel::left("activity_rail")
        .resizable(false)
        .exact_size(56.0)
        .frame(
            egui::Frame::new()
                .fill(p.crust)
                .inner_margin(egui::Margin::symmetric(6, 8)),
        )
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let gh = egui::special_emojis::GITHUB.to_string();
            let search_tip = format!("Search in files ({})", theme::shortcut("Shift+F"));
            let items = [
                (
                    View::FileStatus,
                    "📝",
                    "Changes",
                    "Changes — stage, discard and commit",
                    changes,
                    false,
                ),
                (
                    View::History,
                    "🕘",
                    "History",
                    "History — commits, branches and diffs",
                    0,
                    false,
                ),
                (
                    View::GitHub,
                    gh.as_str(),
                    "GitHub",
                    "GitHub — pull requests, reviews, CI and issues",
                    0,
                    false,
                ),
                (View::Search, "🔍", "Search", search_tip.as_str(), 0, false),
                (
                    View::Agents,
                    "✨",
                    "Agents",
                    "AI agents — chat with Claude Code, Codex or Hermes",
                    waiting,
                    running,
                ),
            ];
            for (view, icon, label, tip, badge, busy) in items {
                if rail_button(ui, icon, label, tab.view == view, badge, busy)
                    .on_hover_text(tip)
                    .clicked()
                {
                    tab.view = view;
                }
            }
        });
}

fn rail_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    selected: bool,
    badge: usize,
    busy: bool,
) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 10.0, p.surface1);
        painter.rect_filled(
            Rect::from_min_size(rect.left_top() + vec2(-6.0, 12.0), vec2(3.0, 26.0)),
            1.5,
            p.accent,
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, 10.0, p.hover);
    }
    let color = if selected {
        p.accent_hover
    } else if resp.hovered() {
        p.text
    } else {
        p.subtext
    };
    painter.text(
        rect.center() + vec2(0.0, -7.0),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(18.0),
        color,
    );
    painter.text(
        rect.center() + vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.0),
        if selected { p.text_strong } else { p.faint },
    );
    if badge > 0 {
        let t = if badge > 99 {
            "99+".to_string()
        } else {
            badge.to_string()
        };
        let w = theme::pill_width(painter, &t);
        theme::paint_pill(
            painter,
            rect.right() - w + 2.0,
            rect.top() + 8.0,
            &t,
            p.accent,
            p.on_accent,
        );
    }
    if busy {
        let c = rect.left_top() + vec2(10.0, 9.0);
        painter.circle_filled(c, 4.0, p.accent_hover);
        painter.circle_stroke(c, 4.0, Stroke::new(1.5, p.crust));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    resp
}

/// Sidebar of the Agents zone: "New chat" and this repository's chats, newest first.
fn agents_sidebar(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    rows: &[crate::agents::RowInfo],
    actions: &mut Vec<Action>,
) {
    use crate::agents::Status;
    let p = pal(ui);
    ui.add_space(6.0);
    ui.label(RichText::new("AGENT CHATS").small().color(p.faint));
    ui.add_space(6.0);
    let w = ui.available_width();
    if ui
        .add_sized(
            [w, 32.0],
            egui::Button::new(RichText::new("✚  New chat").strong().color(p.on_accent))
                .fill(p.accent)
                .stroke(Stroke::NONE),
        )
        .on_hover_text("Ask Claude Code, Codex or Hermes to work on this repository")
        .clicked()
    {
        actions.push(Action::NewAgentTask(String::new()));
    }
    ui.add_space(8.0);
    let auto_page = crate::agents::automations::page_open(ui.ctx());
    let mut autos = SideRow::new(ui, "⏱", "Automations");
    autos.selected = tab.agent_chat.is_none() && auto_page;
    autos.icon_color = p.accent_hover;
    if side_row(ui, autos)
        .on_hover_text("Agent runs on a schedule")
        .clicked()
    {
        tab.agent_chat = None;
        crate::agents::automations::set_page_open(ui.ctx(), true);
    }
    if rows.is_empty() {
        ui.label(RichText::new("No chats yet.").color(p.faint));
        return;
    }
    let mut board = SideRow::new(ui, "▦", "Board — all chats");
    board.selected = tab.agent_chat.is_none() && !auto_page;
    board.icon_color = p.accent_hover;
    if side_row(ui, board).clicked() {
        tab.agent_chat = None;
        crate::agents::automations::set_page_open(ui.ctx(), false);
    }
    ui.add_space(4.0);
    for r in rows {
        let (icon, color, state) = match r.status {
            _ if r.needs => ("●", p.yellow, "needs your input"),
            Status::Running => ("⟳", p.accent_hover, "working…"),
            Status::Idle => ("●", p.green, "waiting for you"),
            Status::Failed => ("⚠", p.red, "stopped with an error"),
            Status::Stopped => ("●", p.faint, "stopped"),
            Status::Merged => ("✔", p.purple, "merged"),
        };
        let selected = tab.agent_chat == Some(r.id);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 8.0, p.selection);
            painter.rect_filled(
                Rect::from_min_size(rect.left_top() + vec2(0.0, 8.0), vec2(3.0, 28.0)),
                1.5,
                p.accent,
            );
        } else if resp.hovered() {
            painter.rect_filled(rect, 8.0, p.hover);
        }
        painter.text(
            pos2(rect.left() + 16.0, rect.top() + 15.0),
            egui::Align2::CENTER_CENTER,
            icon,
            FontId::proportional(12.0),
            color,
        );
        let clip = Rect::from_min_max(
            pos2(rect.left() + 28.0, rect.top()),
            pos2(rect.right() - 6.0, rect.bottom()),
        );
        let tp = painter.with_clip_rect(clip.intersect(ui.clip_rect()));
        tp.text(
            pos2(rect.left() + 28.0, rect.top() + 15.0),
            egui::Align2::LEFT_CENTER,
            &r.title,
            FontId::proportional(13.0),
            if selected { p.sel_text } else { p.text_strong },
        );
        let mut sub = if r.terminal {
            format!("⌨ {} · {state}", r.kind.name())
        } else {
            format!("{} · {state}", r.kind.name())
        };
        if r.queued > 0 {
            sub.push_str(&format!(" · {} queued", r.queued));
        }
        tp.text(
            pos2(rect.left() + 28.0, rect.top() + 32.0),
            egui::Align2::LEFT_CENTER,
            sub,
            FontId::proportional(11.0),
            if r.status == Status::Failed {
                p.red
            } else {
                p.faint
            },
        );
        if resp.on_hover_text(&r.title).clicked() {
            tab.agent_chat = Some(r.id);
        }
        ui.add_space(2.0);
    }
}

/// Right-click menu of a remote in the sidebar.
fn remote_menu(r: &egui::Response, remote: &str, url: &str, actions: &mut Vec<Action>) {
    r.context_menu(|ui| {
        // Which GitHub account this remote uses: the user name in an HTTPS github.com URL.
        let logins: Vec<String> = ui
            .ctx()
            .data(|d| d.get_temp(github_logins_id()))
            .unwrap_or_default();
        let is_github_https =
            url.starts_with("https://") && crate::github::repo_slug(url).is_some();
        if is_github_https && !logins.is_empty() {
            let current = crate::github::url_user(url).map(String::from);
            ui.menu_button("GitHub account", |ui| {
                let set = |user: Option<&str>| Op::RemoteEdit {
                    name: remote.to_string(),
                    new_name: None,
                    url: Some(crate::github::url_with_user(url, user)),
                };
                if ui
                    .radio(current.is_none(), "Active account (whichever is selected)")
                    .clicked()
                {
                    actions.push(Action::Run(set(None)));
                    ui.close();
                }
                for l in &logins {
                    if ui.radio(current.as_deref() == Some(l.as_str()), l).clicked() {
                        actions.push(Action::Run(set(Some(l))));
                        ui.close();
                    }
                }
            });
            ui.separator();
        }
        if ui.button("Fetch").clicked() {
            actions.push(Action::Run(Op::Fetch));
            ui.close();
        }
        if ui.button("Edit name / URL…").clicked() {
            actions.push(Action::EditRemote(remote.to_string()));
            ui.close();
        }
        if ui.add_enabled(!url.is_empty(), egui::Button::new("Copy URL")).clicked() {
            ui.ctx().copy_text(url.to_string());
            ui.close();
        }
        if let Some(web) = crate::github::repo_slug(url).map(|s| format!("https://github.com/{s}")) {
            if ui.button("Open on GitHub").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(web));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Add another remote…").clicked() {
            actions.push(Action::AddRemote);
            ui.close();
        }
        if ui.button("Remove…").clicked() {
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Remove remote".into(),
                text: format!(
                    "Remove the remote '{remote}'?\nIts remote-tracking branches ({remote}/…) are removed from this computer. Nothing changes on the server."
                ),
                op: Op::RemoteRemove(remote.to_string()),
                danger: true,
            }));
            ui.close();
        }
    });
}

fn empty_row(ui: &mut egui::Ui, text: &str) {
    let p = pal(ui);
    let mut row = SideRow::new(ui, "", text);
    row.label_color = p.faint;
    row.tree = true;
    side_row(ui, row);
}

fn local_folder(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    f: &branchtree::Folder,
    depth: usize,
    locals: &[LocalBranch],
    head: Option<usize>,
    actions: &mut Vec<Action>,
) {
    let repo_key = tab.path.display().to_string();
    for sub in &f.folders {
        let default = head.is_some_and(|h| sub.contains(h));
        let (id, mut open) = folder_open(ui, (&repo_key, "local", &sub.path), default);
        if folder_row(ui, depth, &sub.name, open, sub.count())
            .on_hover_text(format!("{}/ · {} branch(es)", sub.path, sub.count()))
            .clicked()
        {
            open = !open;
            ui.ctx().data_mut(|d| d.insert_persisted(id, open));
        }
        if open {
            local_folder(ui, tab, sub, depth + 1, locals, head, actions);
        }
    }
    for leaf in &f.leaves {
        local_branch_row(ui, tab, &locals[leaf.index], &leaf.label, depth, actions);
    }
}

fn local_branch_row(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    b: &LocalBranch,
    label: &str,
    depth: usize,
    actions: &mut Vec<Action>,
) {
    let p = pal(ui);
    let mut row = SideRow::new(ui, if b.is_head { "●" } else { theme::BRANCH }, label);
    row.depth = depth;
    row.tree = true;
    if b.is_head {
        row.icon_color = p.green;
        row.label_color = p.text_strong;
    } else {
        row.icon_color = p.faint;
    }
    if b.ahead > 0 {
        row.chips.push((format!("↑{}", b.ahead), p.accent_hover));
    }
    if b.behind > 0 {
        row.chips.push((format!("↓{}", b.behind), p.orange));
    }
    let full = format!("refs/heads/{}", b.name);
    if !crate::histfilter::visible(tab, &full) {
        (row.icon_color, row.label_color) = (p.faint, p.faint);
    }
    let r = side_row(ui, row);
    crate::branchdnd::row(ui, &r, tab.id, crate::branchdnd::Dragged::local(&b.name));
    let mut vis = crate::histfilter::eye(ui, &r, tab, &full);
    let tip = match &b.upstream {
        Some(up) => format!("{}\nTracking {up}\nDouble-click to checkout", b.name),
        None => format!("{}\nDouble-click to checkout", b.name),
    };
    let r = r.on_hover_text(tip);
    if r.clicked() {
        if let Some(oid) = b.target {
            jump_to(tab, oid);
        }
    }
    if r.double_clicked() && !b.is_head {
        actions.push(Action::Run(Op::Checkout(b.name.clone())));
    }
    let current = tab.refs.head_name.clone().unwrap_or_default();
    r.context_menu(|ui| {
        if ui
            .add_enabled(!b.is_head, egui::Button::new("Checkout"))
            .clicked()
        {
            actions.push(Action::Run(Op::Checkout(b.name.clone())));
            ui.close();
        }
        if ui
            .add_enabled(
                !b.is_head,
                egui::Button::new(format!("Merge {} into {current}", b.name)),
            )
            .clicked()
        {
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Merge".into(),
                text: format!("Merge '{}' into '{current}'?", b.name),
                op: Op::Merge(b.name.clone()),
                danger: false,
            }));
            ui.close();
        }
        if ui
            .add_enabled(
                !b.is_head,
                egui::Button::new(format!("Rebase {current} onto {}", b.name)),
            )
            .clicked()
        {
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Rebase".into(),
                text: format!("Rebase '{current}' onto '{}'?", b.name),
                op: Op::Rebase(b.name.clone()),
                danger: true,
            }));
            ui.close();
        }
        if b.is_head && ui.button("Push…").clicked() {
            actions.push(Action::Dialog(push_dialog_for(tab)));
            ui.close();
        }
        if ui.button("New branch from here…").clicked() {
            actions.push(Action::Dialog(Dialog::NewBranch {
                name: String::new(),
                start: Some(b.name.clone()),
                start_label: b.name.clone(),
                checkout: true,
            }));
            ui.close();
        }
        if ui.button("Copy name").clicked() {
            ui.ctx().copy_text(b.name.clone());
            ui.close();
        }
        let cur = Some(current.as_str()).filter(|c| !c.is_empty());
        crate::compare::ref_menu(ui, &b.name, b.target, cur, actions);
        crate::wc::menus::branch_menu(ui, &b.name, actions);
        crate::histfilter::ref_menu(ui, tab, &full, &mut vis);
        crate::branchui::local_branch_menu(ui, tab, b, actions);
        ui.separator();
        if ui
            .add_enabled(!b.is_head, egui::Button::new("Delete…"))
            .clicked()
        {
            actions.push(Action::Dialog(Dialog::Confirm {
                title: "Delete branch".into(),
                text: format!(
                    "Delete local branch '{}'?\n(Force-deletes even if not merged.)",
                    b.name
                ),
                op: Op::DeleteBranch {
                    name: b.name.clone(),
                    force: true,
                },
                danger: true,
            }));
            ui.close();
        }
    });
    if let Some(v) = vis {
        crate::histfilter::apply(tab, v, ui.ctx());
    }
}

#[allow(clippy::too_many_arguments)]
fn remote_folder(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    f: &branchtree::Folder,
    depth: usize,
    remote: &str,
    rbs: &[&RemoteBranch],
    locals: &[LocalBranch],
    actions: &mut Vec<Action>,
) {
    let repo_key = tab.path.display().to_string();
    for sub in &f.folders {
        let key = format!("{remote}/{}", sub.path);
        let (id, mut open) = folder_open(ui, (&repo_key, "remote", &key), false);
        if folder_row(ui, depth, &sub.name, open, sub.count())
            .on_hover_text(format!(
                "{remote}/{}/ · {} branch(es)",
                sub.path,
                sub.count()
            ))
            .clicked()
        {
            open = !open;
            ui.ctx().data_mut(|d| d.insert_persisted(id, open));
        }
        if open {
            remote_folder(ui, tab, sub, depth + 1, remote, rbs, locals, actions);
        }
    }
    let p = pal(ui);
    for leaf in &f.leaves {
        let rb = rbs[leaf.index];
        let mut row = SideRow::new(ui, theme::BRANCH, &leaf.label);
        row.depth = depth;
        row.tree = true;
        row.icon_color = p.faint;
        let full = format!("refs/remotes/{}", rb.name);
        if !crate::histfilter::visible(tab, &full) {
            row.label_color = p.faint;
        }
        let r = side_row(ui, row);
        crate::branchdnd::row(ui, &r, tab.id, crate::branchdnd::Dragged::remote(&rb.name));
        let mut vis = crate::histfilter::eye(ui, &r, tab, &full);
        let r = r.on_hover_text(format!("{}\nDouble-click to checkout", rb.name));
        if r.clicked() {
            if let Some(oid) = rb.target {
                jump_to(tab, oid);
            }
        }
        let exists = locals.iter().any(|l| l.name == rb.branch);
        let checkout_op = if exists {
            Op::Checkout(rb.branch.clone())
        } else {
            Op::CheckoutRemote {
                remote_branch: rb.name.clone(),
                local: rb.branch.clone(),
            }
        };
        if r.double_clicked() {
            actions.push(Action::Run(checkout_op.clone()));
        }
        r.context_menu(|ui| {
            if ui
                .button(if exists {
                    format!("Checkout {}", rb.branch)
                } else {
                    "Checkout as local tracking branch".to_string()
                })
                .clicked()
            {
                actions.push(Action::Run(checkout_op.clone()));
                ui.close();
            }
            if ui.button("Merge into current").clicked() {
                actions.push(Action::Dialog(Dialog::Confirm {
                    title: "Merge".into(),
                    text: format!("Merge '{}' into the current branch?", rb.name),
                    op: Op::Merge(rb.name.clone()),
                    danger: false,
                }));
                ui.close();
            }
            if ui.button("Copy name").clicked() {
                ui.ctx().copy_text(rb.name.clone());
                ui.close();
            }
            let cur = tab.refs.head_name.as_deref();
            crate::compare::ref_menu(ui, &rb.name, rb.target, cur, actions);
            crate::histfilter::ref_menu(ui, tab, &full, &mut vis);
            crate::branchui::remote_branch_menu(ui, tab, rb, actions);
        });
        if let Some(v) = vis {
            crate::histfilter::apply(tab, v, ui.ctx());
        }
    }
}

fn jump_to(tab: &mut RepoTab, oid: git2::Oid) {
    tab.view = View::History;
    if !tab.search.is_empty() {
        tab.search.clear();
        tab.apply_filter();
    }
    tab.select_commit(oid);
    tab.scroll_to_selected = true;
}

// ---------------------------------------------------------------------------
// History view
// ---------------------------------------------------------------------------

const ROW_H: f32 = 24.0;
const LANE_W: f32 = 14.0;
const COL_HASH: f32 = 72.0;
const COL_AUTHOR: f32 = 150.0;
const COL_DATE: f32 = 140.0;
const COL_GAP: f32 = 10.0;
/// Description never gets narrower than this; Date hides first, then Author shrinks.
const DESC_MIN: f32 = 140.0;

/// History column widths the user dragged to (remembered across restarts).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ColWidths {
    /// `None` = fit the graph's lanes.
    graph: Option<f32>,
    date: f32,
    author: f32,
    hash: f32,
}

impl Default for ColWidths {
    fn default() -> Self {
        Self {
            graph: None,
            date: COL_DATE,
            author: COL_AUTHOR,
            hash: COL_HASH,
        }
    }
}

fn col_widths_id() -> egui::Id {
    egui::Id::unique("history_column_widths")
}

pub fn history_view(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    // Show something useful right away: the newest commit, or the selected commit's own diff
    // again when coming back from File Status (both views share the diff pane).
    let reselect = match (&tab.selected_commit, &tab.diff_target) {
        (None, _) => tab.commits.first().map(|c| c.oid),
        (Some(oid), Some(DiffTarget::Staged { .. } | DiffTarget::Unstaged { .. })) => Some(*oid),
        _ => None,
    };
    if let Some(oid) = reselect {
        tab.select_commit(oid);
    }

    // Commit details + diff (bottom)
    egui::Panel::bottom("commit_details")
        .resizable(true)
        .default_size(330.0)
        .size_range(120.0..=900.0)
        .show(ui, |ui| {
            commit_details(ui, tab, actions);
        });

    egui::CentralPanel::default().show(ui, |ui| {
        crate::conflict::banner(ui, tab, actions);
        crate::bisect::banner(ui, tab, actions);
        crate::rewrite::prepare(ui.ctx(), tab);
        crate::gitflow::paused_banner(ui, tab, actions);
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut tab.search)
                    .hint_text("🔍  Search message, author or SHA…")
                    .margin(vec2(10.0, 6.0))
                    .desired_width(340.0),
            );
            if r.changed() {
                tab.apply_filter();
            }
            if !tab.search.is_empty() && ui.small_button("×").clicked() {
                tab.search.clear();
                tab.apply_filter();
            }
            if let Some(f) = &tab.filtered {
                ui.label(RichText::new(format!("{} match(es)", f.len())).weak());
            }
            if tab.is_loading() {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new("Loading history…").weak());
            }
            crate::histfilter::toolbar(ui, tab);
        });
        ui.add_space(6.0);
        crate::compare::picked_bar(ui, tab, actions);
        crate::histfilter::pills(ui, tab);
        commit_list(ui, tab, actions);
    });
}

fn commit_list(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let show_graph = tab.filtered.is_none();
    let mut widths: ColWidths = ui
        .ctx()
        .data_mut(|d| d.get_persisted(col_widths_id()))
        .unwrap_or_default();
    // wide enough for the lanes, and for the "Graph" header
    let auto_graph = (LANE_W * tab.graph_lanes as f32 + 10.0).max(48.0);
    let mut graph_w = if show_graph {
        widths.graph.unwrap_or(auto_graph)
    } else {
        16.0
    };
    let show_wip = show_graph && !tab.status.is_clean();
    let wip_rows = usize::from(show_wip);
    let n_commits = tab
        .filtered
        .as_ref()
        .map(|f| f.len())
        .unwrap_or(tab.commits.len());
    let more_row = usize::from(tab.filtered.is_none() && tab.commits.len() >= tab.commit_limit);
    let total = wip_rows + n_commits + more_row;

    // Header with draggable column dividers
    let header_h = 22.0;
    let (hrect, _) = ui.allocate_exact_size(vec2(ui.available_width(), header_h), Sense::hover());
    let pl = pal(ui);
    if column_dividers(ui, hrect, show_graph, auto_graph, &mut widths) {
        ui.ctx()
            .data_mut(|d| d.insert_persisted(col_widths_id(), widths));
        if show_graph {
            graph_w = widths.graph.unwrap_or(auto_graph);
        }
    }
    let cols = Columns::new(hrect, graph_w, &widths);
    let painter = ui.painter();
    let weak = pl.faint;
    let font = FontId::proportional(11.5);
    painter.line_segment(
        [hrect.left_bottom(), hrect.right_bottom()],
        Stroke::new(1.0, pl.border),
    );
    for (rect, label) in [
        (cols.graph.translate(vec2(4.0, 0.0)), "Graph"),
        (cols.desc, "Description"),
        (cols.date, "Date"),
        (cols.author, "Author"),
        (cols.hash, "Commit"),
    ] {
        clipped_text(ui, rect, label, font.clone(), weak);
    }
    ui.add_space(2.0);

    // Keyboard navigation
    let nav = ui.ctx().memory(|m| m.focused().is_none());
    let (up, down) = if nav {
        ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        })
    } else {
        (false, false)
    };
    if (up || down) && n_commits > 0 {
        let cur = tab
            .selected_commit
            .and_then(|sel| visible_index_of(tab, sel));
        let next = match cur {
            None => 0,
            Some(i) if up => i.saturating_sub(1),
            Some(i) => (i + 1).min(n_commits - 1),
        };
        let idx = commit_index(tab, next);
        let oid = tab.commits[idx].oid;
        tab.commit_sel.clear();
        tab.select_commit(oid);
        let row = next + wip_rows;
        if row <= tab.history_range.0 || row + 1 >= tab.history_range.1 {
            tab.scroll_to_selected = true;
        }
    }

    let pl = pal(ui);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("commit_list")
        .auto_shrink(false);
    if tab.scroll_to_selected {
        tab.scroll_to_selected = false;
        if let Some(i) = tab
            .selected_commit
            .and_then(|sel| visible_index_of(tab, sel))
        {
            let row = (i + wip_rows) as f32;
            let viewport = ui.available_height();
            scroll = scroll.vertical_scroll_offset((row * ROW_H - viewport / 2.0).max(0.0));
        }
    }

    ui.spacing_mut().item_spacing.y = 0.0;
    let mut select: Option<git2::Oid> = None;
    let mut pick: Option<(git2::Oid, egui::Modifiers)> = None;
    let mut goto_status = false;
    let mut load_more = false;

    scroll.show_rows(ui, ROW_H, total, |ui, range| {
        tab.history_range = (range.start, range.end);
        for row in range {
            let (rect, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
            let cols = Columns::new(rect, graph_w, &widths);

            if show_wip && row == 0 {
                paint_wip_row(ui, rect, &cols, tab, &resp);
                if resp.clicked() {
                    goto_status = true;
                }
                continue;
            }
            let vis = row - wip_rows;
            if vis >= n_commits {
                // "Load more" row
                let r = ui.put(
                    rect,
                    egui::Button::new(format!("Load more commits (showing {})", tab.commits.len())),
                );
                if r.clicked() {
                    load_more = true;
                }
                continue;
            }
            let idx = commit_index(tab, vis);
            let commit = &tab.commits[idx];
            let selected = if tab.commit_sel.is_empty() {
                tab.selected_commit == Some(commit.oid)
            } else {
                tab.commit_sel.contains(&commit.oid)
            };

            // Background
            let row_bg = if selected {
                pl.selection
            } else if resp.hovered() {
                pl.hover
            } else if vis % 2 == 1 {
                pl.stripe
            } else {
                pl.base
            };
            if row_bg != pl.base {
                ui.painter().rect_filled(rect, 0.0, row_bg);
            }
            if selected {
                ui.painter().rect_filled(
                    Rect::from_min_size(rect.left_top(), vec2(3.0, rect.height())),
                    0.0,
                    pl.accent,
                );
            }

            if show_graph {
                let row_g = &tab.graph[idx];
                let is_head = tab.refs.head_oid == Some(commit.oid);
                paint_graph(
                    ui,
                    cols.graph,
                    row_g,
                    is_head,
                    commit.parents.len() > 1,
                    show_wip && vis == 0 && is_head,
                    row_bg,
                );
            } else {
                ui.painter()
                    .circle_filled(cols.graph.center(), 3.5, lane_color(0));
            }

            let text_color = if selected { pl.sel_text } else { pl.text };
            let weak = if selected { pl.text } else { pl.subtext };

            // Description: ref badges + summary
            let mut x = cols.desc.left();
            if let Some(labels) = tab.refs.labels.get(&commit.oid) {
                for (i, l) in labels.iter().enumerate() {
                    let x0 = x;
                    x = paint_badge(ui, l, x, rect.center().y, cols.desc.right());
                    let r = Rect::from_x_y_ranges(
                        x0..=x - 5.0,
                        rect.center().y - 9.0..=rect.center().y + 9.0,
                    );
                    crate::branchdnd::badge(ui, r, l, tab.id, (commit.oid, i));
                }
            }
            x = crate::bisect::paint_mark(
                ui,
                &tab.bisect,
                commit.oid,
                x,
                rect.center().y,
                cols.desc.right(),
            );
            let desc_rect = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(cols.desc.right() - 6.0, rect.bottom()),
            );
            clipped_text(
                ui,
                desc_rect,
                &commit.summary,
                FontId::proportional(13.5),
                text_color,
            );
            clipped_text(
                ui,
                cols.date,
                &format_time(commit),
                FontId::proportional(12.5),
                weak,
            );
            clipped_text(
                ui,
                cols.author,
                &commit.author,
                FontId::proportional(12.5),
                weak,
            );
            clipped_text(
                ui,
                cols.hash,
                &commit.short,
                FontId::monospace(12.0),
                if selected { pl.text } else { pl.faint },
            );
            crate::signing::list_icon(ui, cols.hash, tab.sigs.get(commit.oid));

            let resp = resp.on_hover_text_at_pointer(format!(
                "{}\n\n{} <{}>\n{}",
                commit.message.trim_end(),
                commit.author,
                commit.email,
                commit.oid
            ));
            if resp.clicked() {
                let mods = ui.input(|i| i.modifiers);
                if mods.command || mods.shift {
                    pick = Some((commit.oid, mods));
                } else {
                    select = Some(commit.oid);
                }
            }
            let oid = commit.oid;
            crate::rewrite::drag_row(ui, &resp, rect, commit.oid, &mut tab.rewrite);
            let oid_str = commit.oid.to_string();
            let short = commit.short.clone();
            let summary = commit.summary.clone();
            let current = tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into());
            resp.context_menu(|ui| {
                commit_context_menu(ui, &oid_str, &short, &summary, &current, actions);
                crate::compare::commit_menu(ui, tab, oid, actions);
            });
        }
    });

    crate::rewrite::drag_end(ui, tab, actions);
    crate::signing::want_visible(ui.ctx(), tab);
    if let Some(oid) = select {
        tab.select_commit(oid);
        tab.commit_sel.clear();
        tab.commit_anchor = Some(oid);
    }
    if let Some((oid, mods)) = pick {
        crate::rewrite::commit_click(tab, oid, mods);
        // a ⌘-click that adds a commit also shows it (Compare / Squash read `commit_sel`)
        if !mods.shift && tab.commit_sel.contains(&oid) {
            tab.select_commit(oid);
        }
    }
    if goto_status {
        tab.view = View::FileStatus;
    }
    if load_more {
        actions.push(Action::LoadMore);
    }
}

fn commit_context_menu(
    ui: &mut egui::Ui,
    oid: &str,
    short: &str,
    summary: &str,
    current: &str,
    actions: &mut Vec<Action>,
) {
    if ui.button("Checkout (detached HEAD)").clicked() {
        actions.push(Action::Dialog(Dialog::Confirm {
            title: "Checkout commit".into(),
            text: format!("Checkout {short} in detached HEAD state?"),
            op: Op::CheckoutCommit(oid.into()),
            danger: false,
        }));
        ui.close();
    }
    if ui.button("New branch here…").clicked() {
        actions.push(Action::Dialog(Dialog::NewBranch {
            name: String::new(),
            start: Some(oid.into()),
            start_label: format!("{short} {summary}"),
            checkout: true,
        }));
        ui.close();
    }
    if ui.button("New tag here…").clicked() {
        actions.push(Action::Dialog(Dialog::NewTag {
            name: String::new(),
            commit: oid.into(),
        }));
        ui.close();
    }
    ui.separator();
    if ui.button(format!("Merge into {current}…")).clicked() {
        actions.push(Action::Dialog(Dialog::Confirm {
            title: "Merge".into(),
            text: format!("Merge {short} into '{current}'?"),
            op: Op::Merge(oid.into()),
            danger: false,
        }));
        ui.close();
    }
    if ui.button("Cherry-pick…").clicked() {
        actions.push(Action::Dialog(Dialog::Confirm {
            title: "Cherry-pick".into(),
            text: format!("Apply {short} \"{summary}\" onto '{current}'?"),
            op: Op::CherryPick(oid.into()),
            danger: false,
        }));
        ui.close();
    }
    if ui.button("Revert commit…").clicked() {
        actions.push(Action::Dialog(Dialog::Confirm {
            title: "Revert".into(),
            text: format!("Create a new commit that undoes {short}?"),
            op: Op::Revert(oid.into()),
            danger: false,
        }));
        ui.close();
    }
    if ui
        .button("Interactive rebase…")
        .on_hover_text("Reorder, reword, squash or drop the commits after this one")
        .clicked()
    {
        actions.push(Action::InteractiveRebase(oid.into()));
        ui.close();
    }
    crate::rewrite::menu(ui, oid, actions);
    crate::bisect::menu(ui, oid, actions);
    ui.menu_button(format!("Reset {current} to this commit"), |ui| {
        for (mode, desc, danger) in [
            ("soft", "Soft — keep all changes staged", false),
            ("mixed", "Mixed — keep changes, unstaged", false),
            ("hard", "Hard — DISCARD all local changes", true),
        ] {
            if ui.button(desc).clicked() {
                actions.push(Action::Dialog(Dialog::Confirm {
                    title: format!("Reset ({mode})"),
                    text: format!(
                        "Reset '{current}' to {short}?{}",
                        if danger {
                            "\n\n⚠ Uncommitted changes will be lost permanently."
                        } else {
                            ""
                        }
                    ),
                    op: Op::ResetTo {
                        commit: oid.into(),
                        mode: mode.into(),
                    },
                    danger,
                }));
                ui.close();
            }
        }
    });
    ui.separator();
    if ui.button("Copy SHA").clicked() {
        ui.ctx().copy_text(oid.into());
        ui.close();
    }
    if ui.button("Copy message").clicked() {
        ui.ctx().copy_text(summary.into());
        ui.close();
    }
    crate::wc::menus::commit_menu(ui, oid, current, actions);
}

fn visible_index_of(tab: &RepoTab, oid: git2::Oid) -> Option<usize> {
    match &tab.filtered {
        Some(f) => f.iter().position(|&i| tab.commits[i].oid == oid),
        None => tab.commits.iter().position(|c| c.oid == oid),
    }
}

fn commit_index(tab: &RepoTab, visible: usize) -> usize {
    match &tab.filtered {
        Some(f) => f[visible],
        None => visible,
    }
}

struct Columns {
    graph: Rect,
    desc: Rect,
    date: Rect,
    author: Rect,
    hash: Rect,
}

impl Columns {
    fn new(rect: Rect, graph_w: f32, w: &ColWidths) -> Self {
        // Too narrow? Hide Date first, then shrink Author.
        let room = rect.width() - graph_w - 4.0 - DESC_MIN;
        let mut date_w = w.date;
        let mut author_w = w.author;
        let hash_w = w.hash;
        if date_w + author_w + hash_w + 3.0 * COL_GAP > room {
            date_w = 0.0;
        }
        if author_w + hash_w + 2.0 * COL_GAP > room {
            author_w = (room - hash_w - 2.0 * COL_GAP).max(60.0);
        }
        let (top, bottom) = (rect.top(), rect.bottom());
        let r = rect.right();
        let hash = Rect::from_min_max(pos2(r - hash_w, top), pos2(r, bottom));
        let author = Rect::from_min_max(
            pos2(hash.left() - COL_GAP - author_w, top),
            pos2(hash.left() - COL_GAP, bottom),
        );
        let date = if date_w > 0.0 {
            Rect::from_min_max(
                pos2(author.left() - COL_GAP - date_w, top),
                pos2(author.left() - COL_GAP, bottom),
            )
        } else {
            Rect::from_min_max(pos2(author.left(), top), pos2(author.left(), bottom))
        };
        let graph = Rect::from_min_max(rect.min, pos2(rect.left() + graph_w, bottom));
        let desc = Rect::from_min_max(
            pos2(graph.right() + 4.0, top),
            pos2(date.left() - COL_GAP, bottom),
        );
        Self {
            graph,
            desc,
            date,
            author,
            hash,
        }
    }
}

/// Drag the dividers in the header to resize Graph / Date / Author / Commit (Description takes
/// the rest); double-click a divider to reset that column. Returns true if a width changed.
fn column_dividers(
    ui: &mut egui::Ui,
    hrect: Rect,
    show_graph: bool,
    auto_graph: f32,
    w: &mut ColWidths,
) -> bool {
    #[derive(Clone, Copy)]
    enum Col {
        Graph,
        Date,
        Author,
        Hash,
    }
    let graph_w = if show_graph {
        w.graph.unwrap_or(auto_graph)
    } else {
        16.0
    };
    let cols = Columns::new(hrect, graph_w, w);
    let mut dividers = Vec::new();
    if show_graph {
        dividers.push((Col::Graph, cols.graph.right() + 2.0));
    }
    if cols.date.width() > 0.0 {
        dividers.push((Col::Date, cols.date.left() - COL_GAP / 2.0));
    }
    dividers.push((Col::Author, cols.author.left() - COL_GAP / 2.0));
    dividers.push((Col::Hash, cols.hash.left() - COL_GAP / 2.0));

    let p = pal(ui);
    let mut changed = false;
    for (i, (col, x)) in dividers.into_iter().enumerate() {
        let hit = Rect::from_center_size(pos2(x, hrect.center().y), vec2(9.0, hrect.height()));
        let r = ui.interact(
            hit,
            ui.scope_id().with(("col_divider", i)),
            Sense::click_and_drag(),
        );
        let active = r.hovered() || r.dragged();
        if active {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        ui.painter().line_segment(
            [pos2(x, hrect.top() + 5.0), pos2(x, hrect.bottom() - 5.0)],
            Stroke::new(
                if active { 2.0 } else { 1.0 },
                if active { p.accent } else { p.border_strong },
            ),
        );
        if r.double_clicked() {
            let d = ColWidths::default();
            match col {
                Col::Graph => w.graph = None,
                Col::Date => w.date = d.date,
                Col::Author => w.author = d.author,
                Col::Hash => w.hash = d.hash,
            }
            changed = true;
            continue;
        }
        let dx = r.drag_delta().x;
        if dx == 0.0 {
            continue;
        }
        // Keep Description at least DESC_MIN wide.
        let used = graph_w + 4.0 + w.date + w.author + w.hash + 3.0 * COL_GAP;
        let spare = (hrect.width() - DESC_MIN - used).max(0.0);
        match col {
            Col::Graph => {
                w.graph = Some((graph_w + dx.min(spare)).clamp(16.0, 700.0));
            }
            Col::Date => w.date = (w.date - dx.max(-spare)).clamp(70.0, 320.0),
            Col::Author => w.author = (w.author - dx.max(-spare)).clamp(60.0, 400.0),
            Col::Hash => w.hash = (w.hash - dx.max(-spare)).clamp(50.0, 240.0),
        }
        changed = true;
    }
    changed
}

fn clipped_text(ui: &egui::Ui, rect: Rect, text: &str, font: FontId, color: Color32) {
    if rect.width() <= 4.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.text(
        pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
}

fn paint_badge(ui: &egui::Ui, label: &RefLabel, x: f32, cy: f32, max_x: f32) -> f32 {
    let p = pal(ui);
    let (color, prefix) = match label.kind {
        RefKind::Head => (p.green, "✔ "),
        RefKind::Local => (p.green, ""),
        RefKind::Remote => (p.purple, "☁ "),
        RefKind::Tag => (p.yellow, "🏷 "),
    };
    if x + 30.0 > max_x {
        return x;
    }
    let text = format!("{prefix}{}", label.name);
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(11.5), color);
    let w = (galley.size().x + 12.0).min(max_x - x - 4.0);
    let rect = Rect::from_min_size(pos2(x, cy - 9.0), vec2(w, 18.0));
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let head = label.kind == RefKind::Head;
    painter.rect_filled(
        rect,
        5.0,
        theme::alpha(color, if head { 0.26 } else { 0.15 }),
    );
    painter.rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, theme::alpha(color, if head { 0.8 } else { 0.4 })),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        pos2(rect.left() + 6.0, cy - galley.size().y / 2.0),
        galley,
        color,
    );
    x + w + 5.0
}

fn lane_x(rect: Rect, lane: usize) -> f32 {
    rect.left() + 6.0 + lane as f32 * LANE_W + LANE_W / 2.0
}

#[allow(clippy::too_many_arguments)]
fn paint_graph(
    ui: &egui::Ui,
    rect: Rect,
    row: &GraphRow,
    is_head: bool,
    is_merge: bool,
    wip_above: bool,
    row_bg: Color32,
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let y = |p: Pos| match p {
        Pos::Top => rect.top(),
        Pos::Mid => rect.center().y,
        Pos::Bottom => rect.bottom(),
    };
    for s in &row.segments {
        let p0 = pos2(lane_x(rect, s.from_lane), y(s.from_pos));
        let p1 = pos2(lane_x(rect, s.to_lane), y(s.to_pos));
        let stroke = Stroke::new(2.0, lane_color(s.color));
        if s.from_lane == s.to_lane {
            painter.line_segment([p0, p1], stroke);
        } else {
            let my = (p0.y + p1.y) / 2.0;
            let shape = egui::epaint::CubicBezierShape::from_points_stroke(
                [p0, pos2(p0.x, my), pos2(p1.x, my), p1],
                false,
                Color32::TRANSPARENT,
                stroke,
            );
            painter.add(shape);
        }
    }
    let c = pos2(lane_x(rect, row.lane), rect.center().y);
    let color = row
        .segments
        .iter()
        .find(|s| s.from_lane == row.lane && s.from_pos == Pos::Mid)
        .or_else(|| {
            row.segments
                .iter()
                .find(|s| s.to_lane == row.lane && s.to_pos == Pos::Mid)
        })
        .map(|s| lane_color(s.color))
        .unwrap_or(lane_color(row.lane));
    let pl = pal(ui);
    if wip_above {
        // connector up to the "Uncommitted changes" row
        painter.line_segment([pos2(c.x, rect.top()), c], Stroke::new(1.5, pl.faint));
    }
    // a ring in the row color separates the node from the lines running through it
    if is_head {
        painter.circle_filled(c, 7.5, row_bg);
        painter.circle_filled(c, 5.5, row_bg);
        painter.circle_stroke(c, 5.5, Stroke::new(2.5, color));
        painter.circle_filled(c, 2.2, color);
    } else if is_merge {
        painter.circle_filled(c, 5.0, row_bg);
        painter.circle_filled(c, 3.5, color);
    } else {
        painter.circle_filled(c, 6.0, row_bg);
        painter.circle_filled(c, 4.5, color);
    }
}

fn paint_wip_row(ui: &egui::Ui, rect: Rect, cols: &Columns, tab: &RepoTab, resp: &egui::Response) {
    let pl = pal(ui);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, pl.hover);
    }
    let lane = tab.graph.first().map(|_| {
        // Put the WIP node above HEAD's lane if HEAD is the first commit, else lane 0.
        tab.commits
            .iter()
            .position(|c| Some(c.oid) == tab.refs.head_oid)
            .and_then(|i| tab.graph.get(i))
            .map(|g| g.lane)
            .unwrap_or(0)
    });
    let c = pos2(lane_x(cols.graph, lane.unwrap_or(0)), rect.center().y);
    let head_is_first = tab
        .commits
        .first()
        .map(|c| Some(c.oid) == tab.refs.head_oid)
        .unwrap_or(false);
    if head_is_first {
        ui.painter()
            .line_segment([c, pos2(c.x, rect.bottom())], Stroke::new(1.5, pl.faint));
    }
    ui.painter().circle_filled(c, 5.0, pl.base);
    ui.painter()
        .circle_stroke(c, 5.0, Stroke::new(2.0, pl.orange));
    let n = tab.status.staged.len() + tab.status.unstaged.len();
    clipped_text(
        ui,
        cols.desc,
        &format!(
            "Uncommitted changes ({n} file{})",
            if n == 1 { "" } else { "s" }
        ),
        FontId::proportional(13.5),
        pl.orange,
    );
    clipped_text(ui, cols.hash, "*", FontId::monospace(12.0), pl.faint);
}

fn commit_details(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let Some(oid) = tab.selected_commit else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Select a commit to see its changes").weak());
        });
        return;
    };
    if let Some(i) = tab.refs.stashes.iter().position(|s| s.oid == oid) {
        return crate::wc::stash::details(ui, tab, i, actions);
    }

    egui::Panel::left("commit_files")
        .resizable(true)
        .default_size(380.0)
        .size_range(220.0..=700.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("commit_meta_files")
                .auto_shrink(false)
                .show(ui, |ui| {
                    if let Some(c) = tab.commit_by_oid(oid).cloned() {
                        egui::Grid::new("meta")
                            .num_columns(2)
                            .spacing([8.0, 2.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("Commit").weak());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(c.oid.to_string()).monospace().size(11.5),
                                    );
                                    if ui.small_button("⎘").on_hover_text("Copy SHA").clicked() {
                                        ui.ctx().copy_text(c.oid.to_string());
                                    }
                                    crate::browse::button(ui, c.oid, actions);
                                });
                                ui.end_row();
                                if !c.parents.is_empty() {
                                    ui.label(RichText::new("Parents").weak());
                                    ui.horizontal(|ui| {
                                        for p in &c.parents {
                                            if ui
                                                .link(
                                                    RichText::new(&p.to_string()[..7]).monospace(),
                                                )
                                                .clicked()
                                            {
                                                tab.select_commit(*p);
                                                tab.scroll_to_selected = true;
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }
                                ui.label(RichText::new("Author").weak());
                                ui.label(format!("{} <{}>", c.author, c.email));
                                ui.end_row();
                                if c.committer != c.author {
                                    ui.label(RichText::new("Committer").weak());
                                    ui.label(&c.committer);
                                    ui.end_row();
                                }
                                ui.label(RichText::new("Date").weak());
                                ui.label(format_time(&c));
                                ui.end_row();
                                crate::signing::detail_row(ui, tab, oid);
                                if let Some(checks) = tab.ci.as_ref().filter(|(o, _)| *o == oid) {
                                    ui.label(RichText::new("CI").weak());
                                    ui.horizontal(|ui| match &checks.1 {
                                        Some(list) => {
                                            if let Some((run, job)) =
                                                crate::hub::checks_summary(ui, list)
                                            {
                                                actions.push(Action::OpenRun(run, job));
                                            }
                                        }
                                        None => {
                                            ui.add(egui::Spinner::new().size(12.0));
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                        ui.add_space(6.0);
                        ui.label(RichText::new(c.message.trim_end()).strong());
                        crate::linear::issue_links(ui, &c.message);
                        crate::clickup::task_links(ui, &c.message);
                        ui.separator();
                    } else {
                        // Stash or a commit outside the loaded range
                        ui.label(RichText::new(oid.to_string()).monospace());
                        ui.separator();
                    }
                    let files = tab.commit_files.clone();
                    ui.label(RichText::new(format!("{} file(s) changed", files.len())).weak());
                    for f in &files {
                        let target = DiffTarget::Commit {
                            oid,
                            path: f.path.clone(),
                        };
                        let selected = tab.diff_target.as_ref() == Some(&target);
                        let (r, _) = file_row(ui, f, selected, None);
                        if r.clicked() {
                            tab.select_diff(target);
                        }
                        r.context_menu(|ui| {
                            let repo = &tab.repo.repo;
                            if let Some(q) = crate::restore::file_menu(ui, repo, oid, &f.path, None)
                            {
                                actions.push(crate::restore::to_action(q));
                            }
                        });
                    }
                });
        });

    egui::CentralPanel::default().show(ui, |ui| {
        diffview::diff_view(ui, tab, actions);
    });
}

/// A file row: `[button] X path`. Returns (row response, button clicked).
pub fn file_row(
    ui: &mut egui::Ui,
    f: &FileChange,
    selected: bool,
    button: Option<(&str, &str)>,
) -> (egui::Response, bool) {
    let mut clicked_btn = false;
    let inner = ui.horizontal(|ui| {
        if let Some((icon, tip)) = button {
            if ui.small_button(icon).on_hover_text(tip).clicked() {
                clicked_btn = true;
            }
        }
        let p = pal(ui);
        let kc = kind_color(p, f.kind);
        let (br, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        ui.painter().rect_filled(br, 5.0, theme::alpha(kc, 0.16));
        ui.painter().text(
            br.center(),
            egui::Align2::CENTER_CENTER,
            f.kind.letter(),
            FontId::monospace(11.0),
            kc,
        );
        let (dir, name) = match f.path.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), f.path.clone()),
        };
        let mut job = egui::text::LayoutJob::default();
        let (base, weak) = if selected {
            (p.sel_text, p.text)
        } else {
            (p.text, p.faint)
        };
        let font = FontId::proportional(13.0);
        job.append(&name, 0.0, egui::TextFormat::simple(font.clone(), base));
        if !dir.is_empty() {
            job.append(
                &format!("  {dir}"),
                0.0,
                egui::TextFormat::simple(font, weak),
            );
        }
        ui.add(egui::Button::selectable(selected, job).truncate())
            .on_hover_text(&f.path)
    });
    (inner.inner, clicked_btn)
}

// ---------------------------------------------------------------------------
// File status view
// ---------------------------------------------------------------------------

/// Conflict radar: "⚠ open pull requests also change N of your files", folded open on click.
fn radar_banner(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    if tab.radar.is_empty() {
        return;
    }
    let p = pal(ui);
    let id = ui.make_persistent_id("radar_open");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    egui::Frame::new()
        .fill(theme::alpha(p.orange, 0.10))
        .stroke(egui::Stroke::new(1.0, theme::alpha(p.orange, 0.4)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let prs: std::collections::BTreeSet<u64> =
                tab.radar.iter().flat_map(|h| h.prs.iter().map(|p| p.0)).collect();
            let r = ui
                .add(
                    egui::Label::new(
                        RichText::new(format!(
                            "⚠ {} open pull request(s) also change {} of your files",
                            prs.len(),
                            tab.radar.len()
                        ))
                        .color(p.orange),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_text("Files you're changing (here or in your branch's commits) that open pull requests change too — talk to them before it turns into a conflict");
            if r.clicked() {
                open = !open;
            }
            if open {
                for h in &tab.radar {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&h.path).monospace().small().color(p.text));
                        for (n, title, author) in &h.prs {
                            if ui
                                .link(RichText::new(format!("#{n}")).small())
                                .on_hover_text(format!("{title} — {author}"))
                                .clicked()
                            {
                                actions.push(Action::OpenPr(*n));
                            }
                        }
                    });
                }
            }
        });
    ui.data_mut(|d| d.insert_temp(id, open));
    ui.add_space(4.0);
}

/// A click on row `i` of the Staged (`staged`) or Unstaged list: plain = show its diff,
/// ⌘/Ctrl = add / remove it from the picked files, Shift = pick the range from the last click.
pub fn file_click(
    tab: &mut RepoTab,
    staged: bool,
    files: &[FileChange],
    i: usize,
    mods: egui::Modifiers,
) {
    let target = |p: &str| {
        if staged {
            DiffTarget::Staged {
                path: p.to_string(),
            }
        } else {
            DiffTarget::Unstaged {
                path: p.to_string(),
            }
        }
    };
    if tab.file_sel.0 != staged {
        tab.file_sel = (staged, Default::default());
        tab.file_anchor = None;
    }
    // where the diff is now, in this list
    let current = files
        .iter()
        .position(|f| tab.diff_target.as_ref() == Some(&target(&f.path)));
    if mods.shift {
        if let Some(a) = tab
            .file_anchor
            .filter(|a| a.0 == staged)
            .map(|a| a.1)
            .or(current)
        {
            let (lo, hi) = (a.min(i), a.max(i).min(files.len().saturating_sub(1)));
            tab.file_sel.1 = files[lo..=hi].iter().map(|f| f.path.clone()).collect();
            return;
        }
    }
    if mods.command {
        if tab.file_sel.1.is_empty() {
            if let Some(c) = current {
                tab.file_sel.1.insert(files[c].path.clone());
            }
        }
        let p = files[i].path.clone();
        if !tab.file_sel.1.remove(&p) {
            tab.file_sel.1.insert(p);
        }
        tab.file_anchor = Some((staged, i));
        return;
    }
    tab.file_sel.1.clear();
    tab.file_anchor = Some((staged, i));
    tab.select_diff(target(&files[i].path));
}

/// The picked files of a list (2 or more), still present.
pub fn picked(tab: &RepoTab, staged: bool, files: &[FileChange]) -> Vec<FileChange> {
    if tab.file_sel.0 != staged || tab.file_sel.1.len() < 2 {
        return Vec::new();
    }
    files
        .iter()
        .filter(|f| tab.file_sel.1.contains(&f.path))
        .cloned()
        .collect()
}

fn discard_many(files: &[FileChange]) -> Dialog {
    let (tracked, untracked) = split_tracked(files);
    Dialog::Confirm {
        title: "Discard changes".into(),
        text: format!(
            "Discard the changes in {} file(s)?{}\nThis cannot be undone.",
            files.len(),
            if untracked.is_empty() {
                String::new()
            } else {
                format!("\n{} untracked file(s) will be deleted.", untracked.len())
            }
        ),
        op: Op::Discard { tracked, untracked },
        danger: true,
    }
}

/// "3 files picked — Stage · Discard… · Clear" above a list.
pub fn picked_bar(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    staged: bool,
    sel: &[FileChange],
    unborn: bool,
    actions: &mut Vec<Action>,
) {
    if sel.is_empty() {
        return;
    }
    let p = pal(ui);
    let paths: Vec<String> = sel.iter().map(|f| f.path.clone()).collect();
    egui::Frame::new()
        .fill(theme::alpha(p.accent, 0.12))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} files picked", sel.len())).color(p.text_strong));
                if staged {
                    if ui.small_button("Unstage").clicked() {
                        actions.push(Action::Run(Op::Unstage {
                            paths: paths.clone(),
                            unborn,
                        }));
                        tab.file_sel.1.clear();
                    }
                } else {
                    if ui.small_button("Stage").clicked() {
                        actions.push(Action::Run(Op::Stage(paths.clone())));
                        tab.file_sel.1.clear();
                    }
                    if ui.small_button("Discard…").clicked() {
                        actions.push(Action::Dialog(discard_many(sel)));
                    }
                }
                if ui.small_button("Clear").clicked() {
                    tab.file_sel.1.clear();
                }
            });
        });
}

pub fn file_status_view(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    // Pick the first changed file so the diff pane isn't empty (or still showing a commit).
    if !matches!(
        tab.diff_target,
        Some(DiffTarget::Staged { .. } | DiffTarget::Unstaged { .. })
    ) {
        let first = tab
            .status
            .unstaged
            .first()
            .map(|f| DiffTarget::Unstaged {
                path: f.path.clone(),
            })
            .or_else(|| {
                tab.status.staged.first().map(|f| DiffTarget::Staged {
                    path: f.path.clone(),
                })
            });
        if let Some(t) = first {
            tab.select_diff(t);
        }
    }

    egui::Panel::bottom("commit_box")
        .resizable(true)
        .default_size(170.0)
        .size_range(120.0..=400.0)
        .show(ui, |ui| commit_box(ui, tab, actions));

    egui::Panel::left("status_files")
        .resizable(true)
        .default_size(420.0)
        .size_range(240.0..=800.0)
        .show(ui, |ui| {
            crate::conflict::banner(ui, tab, actions);
            crate::bisect::banner(ui, tab, actions);
            crate::gitflow::paused_banner(ui, tab, actions);
            radar_banner(ui, tab, actions);
            let unborn = tab.repo.is_head_unborn();
            let half = (ui.available_height() / 2.0 - 30.0).max(80.0);

            // Staged
            ui.horizontal(|ui| {
                let p = pal(ui);
                ui.label(RichText::new("Staged files").strong().color(p.text_strong));
                ui.label(RichText::new(tab.status.staged.len().to_string()).color(p.faint));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::filetree::toggle(ui);
                    if ui
                        .add_enabled(!tab.status.staged.is_empty(), egui::Button::new("Unstage all"))
                        .clicked()
                    {
                        actions.push(Action::Run(Op::UnstageAll { unborn }));
                    }
                    crate::absorb::header_button(ui, tab);
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("staged")
                .max_height(half)
                .min_scrolled_height(half)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if crate::filetree::show(ui, tab, true, unborn, actions) {
                        return;
                    }
                    if tab.status.staged.is_empty() {
                        ui.label(RichText::new("Nothing staged yet").weak());
                    }
                    let files = tab.status.staged.clone();
                    let sel = picked(tab, true, &files);
                    picked_bar(ui, tab, true, &sel, unborn, actions);
                    let mods = ui.input(|i| i.modifiers);
                    for (i, f) in files.iter().enumerate() {
                        let target = DiffTarget::Staged { path: f.path.clone() };
                        let in_sel = sel.iter().any(|s| s.path == f.path);
                        let selected = in_sel || (sel.is_empty() && tab.diff_target.as_ref() == Some(&target));
                        let (r, btn) = file_row(ui, f, selected, Some(("−", "Unstage")));
                        if btn || r.double_clicked() {
                            actions.push(Action::Run(Op::Unstage { paths: vec![f.path.clone()], unborn }));
                        } else if r.clicked() {
                            file_click(tab, true, &files, i, mods);
                        }
                        r.context_menu(|ui| file_menu(ui, tab, f, &sel, in_sel, true, unborn, actions));
                    }
                });

            ui.add_space(8.0);
            // Unstaged
            ui.horizontal(|ui| {
                let p = pal(ui);
                ui.label(RichText::new("Unstaged files").strong().color(p.text_strong));
                ui.label(RichText::new(tab.status.unstaged.len().to_string()).color(p.faint));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let any = !tab.status.unstaged.is_empty();
                    if ui.add_enabled(any, egui::Button::new("Stage all")).clicked() {
                        actions.push(Action::Run(Op::StageAll));
                    }
                    if ui.add_enabled(any, egui::Button::new("Discard all…")).clicked() {
                        let (tracked, untracked) = split_tracked(&tab.status.unstaged);
                        actions.push(Action::Dialog(Dialog::Confirm {
                            title: "Discard changes".into(),
                            text: format!(
                                "Discard ALL unstaged changes in {} file(s)?\nUntracked files will be deleted.\nThis cannot be undone.",
                                tab.status.unstaged.len()
                            ),
                            op: Op::Discard { tracked, untracked },
                            danger: true,
                        }));
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("unstaged")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if crate::filetree::show(ui, tab, false, unborn, actions) {
                        return;
                    }
                    if tab.status.unstaged.is_empty() {
                        ui.label(RichText::new("Working copy is clean ✔").weak());
                    }
                    let files = tab.status.unstaged.clone();
                    let sel = picked(tab, false, &files);
                    picked_bar(ui, tab, false, &sel, unborn, actions);
                    let mods = ui.input(|i| i.modifiers);
                    for (i, f) in files.iter().enumerate() {
                        let target = DiffTarget::Unstaged { path: f.path.clone() };
                        let in_sel = sel.iter().any(|s| s.path == f.path);
                        let selected = in_sel || (sel.is_empty() && tab.diff_target.as_ref() == Some(&target));
                        let (r, btn) = file_row(ui, f, selected, Some(("+", "Stage")));
                        if btn || r.double_clicked() {
                            actions.push(Action::Run(Op::Stage(vec![f.path.clone()])));
                        } else if r.clicked() {
                            file_click(tab, false, &files, i, mods);
                        }
                        r.context_menu(|ui| file_menu(ui, tab, f, &sel, in_sel, false, unborn, actions));
                    }
                });
        });

    egui::CentralPanel::default().show(ui, |ui| {
        if matches!(tab.diff_target, Some(DiffTarget::Commit { .. })) {
            // working copy is clean: don't show the History selection here
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("No local changes").weak());
            });
        } else if let Some(path) = selected_conflict(tab) {
            crate::conflict::view(ui, tab, &path, actions);
        } else {
            diffview::diff_view(ui, tab, actions);
        }
    });
}

/// The selected working-copy file, if it has conflicts.
fn selected_conflict(tab: &RepoTab) -> Option<String> {
    let path = match &tab.diff_target {
        Some(DiffTarget::Unstaged { path } | DiffTarget::Staged { path }) => path,
        _ => return None,
    };
    tab.status
        .unstaged
        .iter()
        .chain(&tab.status.staged)
        .any(|f| &f.path == path && f.kind == ChangeKind::Conflicted)
        .then(|| path.clone())
}

pub fn discard_dialog(f: &FileChange, tracked: Vec<String>, untracked: Vec<String>) -> Dialog {
    let what = if f.kind == ChangeKind::Untracked {
        "Delete untracked file"
    } else {
        "Discard changes to"
    };
    Dialog::Confirm {
        title: "Discard changes".into(),
        text: format!("{what} '{}'?\nThis cannot be undone.", f.path),
        op: Op::Discard { tracked, untracked },
        danger: true,
    }
}

/// Context menu of a file in the Staged (`staged`) or Unstaged list (list and tree views);
/// `sel` = the picked files, `in_sel` = this file is one of them.
#[allow(clippy::too_many_arguments)]
pub fn file_menu(
    ui: &mut egui::Ui,
    tab: &RepoTab,
    f: &FileChange,
    sel: &[FileChange],
    in_sel: bool,
    staged: bool,
    unborn: bool,
    actions: &mut Vec<Action>,
) {
    if staged {
        if in_sel {
            if ui.button(format!("Unstage {} files", sel.len())).clicked() {
                let paths = sel.iter().map(|f| f.path.clone()).collect();
                actions.push(Action::Run(Op::Unstage { paths, unborn }));
                ui.close();
            }
            ui.separator();
        }
        if ui.button("Unstage").clicked() {
            actions.push(Action::Run(Op::Unstage {
                paths: vec![f.path.clone()],
                unborn,
            }));
            ui.close();
        }
    } else {
        if in_sel {
            if ui.button(format!("Stage {} files", sel.len())).clicked() {
                actions.push(Action::Run(Op::Stage(
                    sel.iter().map(|f| f.path.clone()).collect(),
                )));
                ui.close();
            }
            if ui.button(format!("Discard {} files…", sel.len())).clicked() {
                actions.push(Action::Dialog(discard_many(sel)));
                ui.close();
            }
            ui.separator();
        }
        if ui.button("Stage").clicked() {
            actions.push(Action::Run(Op::Stage(vec![f.path.clone()])));
            ui.close();
        }
        if ui.button("Discard changes…").clicked() {
            let (tracked, untracked) = split_tracked(std::slice::from_ref(f));
            actions.push(Action::Dialog(discard_dialog(f, tracked, untracked)));
            ui.close();
        }
    }
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(f.path.clone());
        ui.close();
    }
    crate::lfs::file_menu(ui, tab, &f.path, actions);
    let picked = if in_sel { sel } else { &[] };
    crate::wc::menus::file_menu(ui, tab, f, picked, staged, actions);
}

pub fn split_tracked(files: &[FileChange]) -> (Vec<String>, Vec<String>) {
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    for f in files {
        if f.kind == ChangeKind::Untracked {
            untracked.push(f.path.clone());
        } else {
            tracked.push(f.path.clone());
        }
    }
    (tracked, untracked)
}

fn commit_box(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    ui.add_space(4.0);
    let branch = tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into());
    ui.horizontal(|ui| {
        let p = pal(ui);
        ui.label(RichText::new("Commit to").color(p.subtext));
        ui.label(
            RichText::new(format!("{} {branch}", theme::BRANCH))
                .strong()
                .color(p.text_strong),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if tab.ai_msg.is_some() {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(
                    RichText::new("Writing a message…")
                        .small()
                        .color(p.accent_hover),
                );
            } else {
                let r = ui
                    .add_enabled(
                        !tab.status.staged.is_empty(),
                        egui::Button::new(RichText::new("✨ Write message").small()),
                    )
                    .on_hover_text("Claude Code writes a commit message from the staged changes")
                    .on_disabled_hover_text("Stage some changes first");
                if r.clicked() {
                    actions.push(Action::AiCommitMessage);
                }
            }
            crate::wc::commitx::header_buttons(ui, tab);
            ui.label(
                RichText::new(format!("{} to commit", theme::shortcut("Enter")))
                    .weak()
                    .small(),
            );
        });
    });
    crate::wc::commitx::before_editor(ui, tab);
    // the team's commit message rule, checked as you type
    let rule = match &tab.team {
        Some(Ok(t)) => t.check_message(&tab.commit_msg),
        Some(Err(e)) => Some(e.clone()),
        None => None,
    };
    let editor = egui::TextEdit::multiline(&mut tab.commit_msg)
        .hint_text("Commit message (first line = summary)")
        .margin(vec2(10.0, 8.0))
        .desired_width(f32::INFINITY)
        .desired_rows(3);
    let avail = (ui.available_height() - 36.0 - if rule.is_some() { 18.0 } else { 0.0 }).max(40.0);
    let resp = ui.add_sized([ui.available_width(), avail], editor);
    if let Some(r) = &rule {
        ui.label(
            RichText::new(format!("⚠ {r}"))
                .small()
                .color(pal(ui).orange),
        );
    }

    let can_commit = !tab.commit_msg.trim().is_empty()
        && (!tab.status.staged.is_empty() || tab.amend)
        && crate::wc::commitx::message_ready(tab);
    let shortcut =
        resp.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));

    ui.horizontal(|ui| {
        let was = tab.amend;
        ui.add_enabled_ui(!tab.repo.is_head_unborn(), |ui| {
            ui.checkbox(&mut tab.amend, "Amend last commit");
        });
        if tab.amend && !was && tab.commit_msg.trim().is_empty() {
            if let Some(m) = tab.repo.head_message() {
                tab.commit_msg = m;
            }
        }
        ui.checkbox(&mut tab.push_after_commit, "Push changes immediately");
        crate::wc::commitx::options_menu(ui, tab, actions);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if tab.push_after_commit {
                "  Commit & Push  "
            } else {
                "  Commit  "
            };
            if theme::primary_button(ui, label, can_commit).clicked() || (shortcut && can_commit) {
                // First push of a branch (e.g. a remote was just added): set its upstream.
                let has_upstream = tab.head_branch().is_some_and(|b| b.upstream.is_some());
                let upstream = match (&tab.refs.head_name, tab.refs.remote_names.first()) {
                    (Some(branch), Some(remote))
                        if tab.push_after_commit && !has_upstream && !tab.refs.head_detached =>
                    {
                        Some((remote.clone(), branch.clone()))
                    }
                    _ => None,
                };
                actions.push(Action::Run(Op::Commit {
                    message: crate::wc::commitx::message_to_commit(tab),
                    amend: tab.amend,
                    upstream,
                    push: tab.push_after_commit,
                    opts: tab.wc.commit.opts.clone(),
                }));
            }
            if tab.status.staged.is_empty() && !tab.amend {
                ui.label(RichText::new("Stage files to commit").weak());
            }
        });
    });
}
