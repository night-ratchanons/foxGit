//! The chat-first shell around the pages (the Orca-like layout): the sidebar — Search · Inbox ·
//! Tasks · Automations, then every open project with its chats under it —, the tab strip of the
//! shown project (its open chats and pages, `NavSaved` keeps them per project) and the status
//! bar (branch, sync, changes, runs, CI, the running job, the update, AI usage). Navigation
//! itself (`place` / `go` / `go_*`) stays in `chrome.rs`.

use super::{push_dialog_for, update_button_text, Action, Dialog, FoxGitApp};
use crate::agents::overview::{Group as ChatGroup, Ws};
use crate::home::Ci;
use crate::nav::model::{self as nm, HomeItem, Item, Place, Tab};
use crate::nav::{self, Lead, Right};
use crate::shell::{self, model};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, Rect, Stroke};
use std::path::PathBuf;

/// What a click in the shell asks for (applied once it's drawn).
enum ShellEv {
    Go(Place),
    Palette,
    Tasks,
    NewChat(Option<PathBuf>),
    Select(usize),
    /// A project's own folder: Git.
    Main(PathBuf),
    CloseTab(usize, Tab),
    Project(usize, nav::RailMenu),
    /// A chat's right-click menu.
    Rename(usize, u64),
    Hide(u64),
    /// Delete chat: at once when nothing would be lost, else the Discard question.
    Delete(u64),
    /// Take a project's merged chats off the list.
    ClearDone(PathBuf),
    /// A project dragged to another place in the list: before that project (None = last),
    /// into its group.
    Place {
        from: usize,
        before: Option<usize>,
    },
    /// A project into a group (None = out of its group).
    ToGroup(usize, Option<usize>),
    /// A new group (with this project in it).
    NewGroup(Option<usize>),
    FoldGroup(usize),
    RenameGroup(usize),
    GroupColor(usize, usize),
    DeleteGroup(usize),
    /// Pin / unpin a chat.
    Pin(u64),
    /// Unfold / fold a project's whole chat list.
    MoreChats(String),
    /// A chat of any project (opened when it isn't).
    Chat(PathBuf, u64),
    ToggleRun,
    RunTask(String, String),
    NewTerminal,
    Focus(usize),
    Url(String),
    Theme,
}

/// The order of a project's chats in the tree: what needs you, then what works, what's ready.
fn chat_rank(w: &Ws) -> (u8, bool) {
    let g = match w.group {
        ChatGroup::NeedsYou => 0,
        ChatGroup::Working => 1,
        ChatGroup::Ready => 2,
        ChatGroup::Idle => 3,
        ChatGroup::Done => 4,
    };
    (g, !w.asks)
}

fn failed(w: &Ws) -> bool {
    w.why.starts_with("stopped")
}

impl FoxGitApp {
    // ------------------------------------------------------------------ sidebar

    /// The sidebar: the app's name (its menu), Search · Inbox · Tasks · Automations, the
    /// projects with their chats, and Settings / notifications / theme / account at its foot.
    pub(super) fn sidebar_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        actions: &mut Vec<Action>,
    ) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let mut ev = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;

        // the app: logo + name, its menu (open, clone, projects, theme, updates)
        ui.add_space(10.0);
        let brand = self.brand_row(ui);
        egui::Popup::menu(&brand).show(|ui| self.repo_menu(ui, actions));
        ui.add_space(6.0);

        // Dashboard · Search · Inbox · Tasks · Automations
        let c = model::counts(ws);
        let working = c.working.to_string();
        let r = nav::item(
            ui,
            "gauge",
            "Dashboard",
            if c.working > 0 {
                Right::Pill(&working, p.accent_hover)
            } else {
                Right::None
            },
            place == Place::Home(HomeItem::Dashboard),
            0.0,
        );
        if r.on_hover_text("Every chat of every project at a glance — live")
            .clicked()
        {
            ev.push(ShellEv::Go(Place::Home(HomeItem::Dashboard)));
        }
        let key = shell::jump_shortcut();
        if nav::item(ui, "search", "Search", Right::Faint(&key), false, 0.0)
            .on_hover_text("Chats, files, tasks, commands")
            .clicked()
        {
            ev.push(ShellEv::Palette);
        }
        let inbox_on = matches!(
            place,
            Place::Home(HomeItem::Board | HomeItem::NeedsYou | HomeItem::Working | HomeItem::Ready)
        );
        let needs = c.needs.to_string();
        let r = nav::item(
            ui,
            "inbox",
            "Inbox",
            if c.needs > 0 {
                Right::Pill(&needs, p.yellow)
            } else {
                Right::None
            },
            inbox_on,
            0.0,
        );
        if r.on_hover_text("Chats of every project — what needs you, works, is ready")
            .clicked()
        {
            ev.push(ShellEv::Go(Place::Home(HomeItem::Board)));
        }
        let tasks_on = matches!(
            place,
            Place::Project(_, Item::Tasks)
                | Place::Home(HomeItem::ClickUp | HomeItem::Linear | HomeItem::GitHubInbox)
        );
        let fresh = self.clickup.alert_count(None);
        let fresh_t = format!("{fresh} new");
        let r = nav::item(
            ui,
            "tasks",
            "Tasks",
            if fresh > 0 {
                Right::Pill(&fresh_t, p.orange)
            } else {
                Right::None
            },
            tasks_on,
            0.0,
        );
        if r.on_hover_text("ClickUp · Linear · GitHub — tick tasks and hand them to a chat")
            .clicked()
        {
            ev.push(ShellEv::Tasks);
        }
        let autos_on = matches!(
            place,
            Place::Home(HomeItem::Automations) | Place::Project(_, Item::Automations)
        );
        let n_auto = self.agents.auto.list.len();
        let autos = n_auto.to_string();
        let r = nav::item(
            ui,
            "timer",
            "Automations",
            if n_auto > 0 {
                Right::Faint(&autos)
            } else {
                Right::None
            },
            autos_on,
            0.0,
        );
        if r.on_hover_text("Agent runs on a schedule").clicked() {
            ev.push(ShellEv::Go(Place::Home(HomeItem::Automations)));
        }

        // the projects (they scroll; the foot stays)
        const FOOT_H: f32 = 46.0;
        ui.add_space(8.0);
        let list = Rect::from_min_max(
            pos2(full.left(), ui.cursor().top()),
            pos2(full.right(), full.bottom() - FOOT_H),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let add = nav::side_heading(
                ui,
                "Projects",
                "Open a folder, clone, or pick a recent project",
            );
            egui::Popup::menu(&add).show(|ui| self.projects_menu(ui));
            egui::ScrollArea::vertical()
                .id_salt("side_tree")
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    self.project_tree(ui, ws, place, &mut ev);
                    ui.add_space(12.0);
                });
        });

        // the foot: Settings, notifications, theme, the GitHub account
        let foot = Rect::from_min_max(pos2(full.left(), full.bottom() - FOOT_H), full.max);
        ui.painter()
            .hline(foot.x_range(), foot.top(), Stroke::new(1.0, p.border));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(foot.shrink2(vec2(10.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                self.side_foot(ui, &mut ev);
            },
        );
        for e in ev {
            self.apply_shell_event(e, &ctx);
        }
        self.group_window(&ctx);
    }

    /// Logo + "FoxLayers": the app's menu.
    fn brand_row(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let p = theme::pal(ui);
        let (outer, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::click());
        let rect = outer.shrink2(vec2(8.0, 0.0));
        if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, p.hover);
        }
        let logo =
            Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(24.0, 24.0));
        if let Some(id) = self.shell.logo(ui.ctx()) {
            egui::Image::new((id, logo.size()))
                .corner_radius(6.0)
                .paint_at(ui, logo);
        }
        let g = ui.painter().layout_job(theme::weighted_job(
            "FoxLayers",
            14.5,
            theme::BOLD,
            p.text_strong,
        ));
        ui.painter().galley(
            pos2(logo.right() + 10.0, rect.center().y - g.size().y / 2.0),
            g,
            p.text_strong,
        );
        theme::paint_caret(
            ui.painter(),
            pos2(rect.right() - 12.0, rect.center().y),
            true,
            p.faint,
        );
        resp.on_hover_text("FoxLayers menu — open, clone, projects, theme, updates")
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// Every open project, its chats under it: the shown project has them all (pinned first,
    /// the first `SHOW` unless unfolded, its Tasks, New chat); the others only what needs you,
    /// works or says something new. With groups, each group has a header (click folds it) and
    /// the projects without one come last.
    fn project_tree(&mut self, ui: &mut egui::Ui, ws: &[Ws], place: Place, ev: &mut Vec<ShellEv>) {
        /// Chats of the shown project listed before "Show n more".
        const SHOW: usize = 6;
        let p = theme::pal(ui);
        let colors = self.tab_colors();
        let names: Vec<String> = self.tabs.iter().map(|t| t.name.clone()).collect();
        let marks = nm::distinct_initials(&names);
        let shown = match place {
            Place::Project(i, item) => Some((i, item)),
            _ => None,
        };
        if self.tabs.is_empty() {
            let r = nav::tree_row(
                ui,
                Lead::Icon("folder"),
                "Open a folder…",
                Right::None,
                false,
            );
            if r.clicked() {
                self.pick_folder();
            }
            return;
        }
        // read / unread: what's on screen now counts as read
        let now = chrono::Utc::now().timestamp();
        let shown_chat = match shown {
            Some((_, Item::Chat(id))) => Some(id),
            _ => None,
        };
        for w in ws {
            self.nav
                .observe(w.id, w.since, shown_chat == Some(w.id), now);
        }
        let alive: Vec<u64> = ws.iter().map(|w| w.id).collect();
        self.nav.prune_seen(&alive);

        let new_key = shell::new_workspace_shortcut();
        let groups = self.nav.groups.clone();
        // what waits for you in each group (its folded header says it)
        let needs_in = |g: &nm::ProjectGroup| {
            ws.iter()
                .filter(|w| {
                    w.group == ChatGroup::NeedsYou
                        && g.projects
                            .iter()
                            .any(|p| model::same(&w.repo, std::path::Path::new(p)))
                })
                .count()
        };
        // project rows (tab index) and group headers, for dragging a project around
        let mut heads: Vec<(egui::Rect, usize)> = Vec::new();
        let mut gheads: Vec<(egui::Rect, Option<usize>)> = Vec::new();
        let mut dragging: Option<(usize, f32)> = None;
        let mut dropped: Option<(usize, f32)> = None;
        let mut current: Option<Option<usize>> = None;
        for i in 0..self.tabs.len() {
            let path = self.tabs[i].path.clone();
            let key = path.display().to_string();
            let gi = self.nav.group_of(&key);
            let item = shown.filter(|(a, _)| *a == i).map(|(_, it)| it);
            let active = item.is_some();
            // a group's header, before its first project
            if !groups.is_empty() && current != Some(gi) {
                current = Some(gi);
                ui.add_space(6.0);
                match gi {
                    Some(k) => {
                        let g = &groups[k];
                        let (r, gg, gb) = nm::GROUP_COLORS[g.color % nm::GROUP_COLORS.len()];
                        let r = nav::group_header(
                            ui,
                            &g.name,
                            egui::Color32::from_rgb(r, gg, gb),
                            Some(g.collapsed),
                            needs_in(g),
                        );
                        gheads.push((r.rect, Some(k)));
                        if r.clicked() {
                            ev.push(ShellEv::FoldGroup(k));
                        }
                        r.context_menu(|ui| group_menu(ui, k, g.color, ev));
                    }
                    None => {
                        let r = nav::group_header(ui, "Other projects", p.faint, None, 0);
                        gheads.push((r.rect, None));
                        r.on_hover_text("Projects in no group — drag one onto a group, or right-click it → Move to group");
                    }
                }
            }
            if gi.is_some_and(|k| groups[k].collapsed) && !active {
                continue;
            }
            // its live chats, without the ones hidden by hand; pinned first
            let mut mine: Vec<&Ws> = ws
                .iter()
                .filter(|w| {
                    model::same(&w.repo, &path)
                        && w.group != ChatGroup::Done
                        && !self.nav.is_hidden(w.id)
                })
                .collect();
            mine.sort_by_key(|w| (!self.nav.is_pinned(w.id), chat_rank(w)));
            let merged = ws
                .iter()
                .filter(|w| model::same(&w.repo, &path) && w.group == ChatGroup::Done)
                .count();
            let hidden = ws
                .iter()
                .filter(|w| {
                    model::same(&w.repo, &path)
                        && w.group != ChatGroup::Done
                        && self.nav.is_hidden(w.id)
                })
                .count();
            let fresh_n = self.clickup.alert_count(Some(&path));
            let fresh = fresh_n > 0;
            // its open ClickUp tasks (read now and then, only for the project shown)
            let task_n = if active {
                self.clickup.project_count(&path)
            } else {
                None
            };
            let running = self.tabs[i].run.sessions().iter().any(|s| s.alive);
            let t = &self.tabs[i];
            let changes = t.status.staged.len() + t.status.unstaged.len();
            let branch = if t.refs.head_detached {
                "detached HEAD".to_string()
            } else {
                t.refs
                    .head_name
                    .clone()
                    .unwrap_or_else(|| "no branch".into())
            };
            let name = t.name.clone();
            let more_open = self.navui.side_more.contains(&key);
            ui.push_id(&key, |ui| {
                ui.add_space(2.0);
                let needs = mine
                    .iter()
                    .filter(|w| w.group == ChatGroup::NeedsYou)
                    .count();
                let working = mine.iter().any(|w| w.group == ChatGroup::Working);
                let r = nav::tree_project(
                    ui,
                    &nav::TreeProject {
                        initials: marks.get(i).map_or("", String::as_str),
                        color: colors.get(i).copied().unwrap_or(p.accent),
                        name: &name,
                        needs: if active { 0 } else { needs },
                        working: working && !active,
                        running,
                        fresh,
                        active,
                    },
                );
                heads.push((r.rect, i));
                if r.dragged() {
                    dragging = r.interact_pointer_pos().map(|q| (i, q.y));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                if r.drag_stopped() {
                    if let Some(q) = ui.ctx().pointer_latest_pos() {
                        dropped = Some((i, q.y));
                    }
                }
                let tip = if changes > 0 {
                    format!("{}\n{branch} · {changes} changed", path.display())
                } else {
                    format!("{}\n{branch}", path.display())
                };
                let r = r.on_hover_text(tip);
                if r.clicked() {
                    ev.push(ShellEv::Select(i));
                }
                let in_group = self.nav.group_of(&key);
                r.context_menu(|ui| project_menu(ui, i, &path, &groups, in_group, ev));
                if active && (fresh_n > 0 || task_n.is_some_and(|n| n > 0)) {
                    // its tasks (ClickUp's Lists linked to it, GitHub issues, Linear)
                    let new_t = format!("{fresh_n} new");
                    let open_t = task_n.map(|n| n.to_string()).unwrap_or_default();
                    let r = nav::tree_row(
                        ui,
                        Lead::Icon("tasks"),
                        "Tasks",
                        if fresh_n > 0 {
                            Right::Color(&new_t, p.orange)
                        } else {
                            Right::Faint(&open_t)
                        },
                        item == Some(Item::Tasks),
                    )
                    .on_hover_text(match task_n {
                        Some(n) => format!(
                            "This project's tasks — {n} open in its ClickUp Lists. Tick them and hand them to a chat"
                        ),
                        None => "This project's tasks — ClickUp, GitHub issues, Linear".into(),
                    });
                    if r.clicked() {
                        ev.push(ShellEv::Go(Place::Project(i, Item::Tasks)));
                    }
                }
                let rows: Vec<&&Ws> = if active {
                    let n = if more_open { mine.len() } else { SHOW };
                    // the chat shown is always listed
                    let mut v: Vec<&&Ws> = mine.iter().take(n).collect();
                    if let Some(w) = mine
                        .iter()
                        .skip(n)
                        .find(|w| item == Some(Item::Chat(w.id)))
                    {
                        v.push(w);
                    }
                    v
                } else {
                    mine.iter()
                        .filter(|w| {
                            matches!(w.group, ChatGroup::NeedsYou | ChatGroup::Working)
                                || self.nav.unread(w.id, w.since)
                                || self.nav.is_pinned(w.id)
                        })
                        .take(4)
                        .collect()
                };
                let listed = rows.len();
                for w in rows {
                    let right = nm::chat_right(w);
                    let tone = match w.group {
                        ChatGroup::NeedsYou if failed(w) => Right::Color(&right, p.red),
                        ChatGroup::NeedsYou => Right::Color(&right, p.yellow),
                        ChatGroup::Ready => Right::Color(&right, p.accent_hover),
                        _ => Right::Faint(&right),
                    };
                    let on = item == Some(Item::Chat(w.id));
                    let mark = nav::RowMark {
                        unread: !on && self.nav.unread(w.id, w.since),
                        pinned: self.nav.is_pinned(w.id),
                    };
                    let r = nav::tree_row_ex(
                        ui,
                        Lead::Chat(w.group, failed(w)),
                        &w.title,
                        tone,
                        on,
                        mark,
                    )
                    .on_hover_text(format!(
                        "{}\n{} · {} · from {}",
                        w.title,
                        nm::chat_meta(w),
                        w.branch,
                        w.base
                    ));
                    if r.clicked() {
                        ev.push(ShellEv::Go(Place::Project(i, Item::Chat(w.id))));
                    }
                    let id = w.id;
                    let pinned = mark.pinned;
                    r.context_menu(|ui| chat_menu(ui, i, id, pinned, ev));
                }
                if active {
                    // the rest of its chats, folded
                    let rest = mine.len().saturating_sub(listed);
                    if rest > 0 || more_open && mine.len() > SHOW {
                        let label = if more_open {
                            "Show fewer".to_string()
                        } else {
                            format!("Show {rest} more")
                        };
                        if nav::tree_row(ui, Lead::Icon("dots"), &label, Right::None, false)
                            .clicked()
                        {
                            ev.push(ShellEv::MoreChats(key.clone()));
                        }
                    }
                    if merged + hidden > 0 {
                        let plural = |n: usize, w: &str| {
                            if n == 1 {
                                format!("1 {w} chat")
                            } else {
                                format!("{n} {w} chats")
                            }
                        };
                        let label = match (merged, hidden) {
                            (m, 0) => plural(m, "merged"),
                            (0, h) => plural(h, "hidden"),
                            (m, h) => format!("{m} merged · {h} hidden"),
                        };
                        let on = item == Some(Item::Board);
                        let r = nav::tree_row(ui, Lead::Icon("board"), &label, Right::None, on);
                        // merged ones: a Clear button on hover
                        let clear = merged > 0
                            && ui.rect_contains_pointer(r.rect)
                            && ui
                                .put(
                                    egui::Rect::from_min_size(
                                        egui::pos2(r.rect.right() - 56.0, r.rect.center().y - 10.0),
                                        egui::vec2(48.0, 20.0),
                                    ),
                                    egui::Button::new(egui::RichText::new("Clear").small()),
                                )
                                .on_hover_text("Take the merged chats off the list — their work is merged; ⌘K still finds them")
                                .clicked();
                        if clear {
                            ev.push(ShellEv::ClearDone(path.clone()));
                        } else if r
                            .on_hover_text("Every chat of this project, as a board")
                            .clicked()
                        {
                            ev.push(ShellEv::Go(Place::Project(i, Item::Board)));
                        }
                    }
                    if nav::tree_row(
                        ui,
                        Lead::Icon("plus"),
                        "New chat",
                        Right::Faint(&new_key),
                        item == Some(Item::NewChat),
                    )
                    .on_hover_text("Start a chat with an agent in this project")
                    .clicked()
                    {
                        ev.push(ShellEv::NewChat(Some(path.clone())));
                    }
                }
                ui.add_space(if active { 8.0 } else { 2.0 });
            });
        }
        // a dragged project: onto a group's header = into that group; between projects = there
        // (and into the group of the project it lands before)
        let x = ui.max_rect().x_range();
        if let Some((_, y)) = dragging {
            if let Some((rect, _)) = gheads.iter().find(|(r, _)| r.y_range().contains(y)) {
                ui.painter().rect_stroke(
                    rect.shrink2(vec2(8.0, 1.0)),
                    6.0,
                    Stroke::new(1.5, p.accent),
                    egui::StrokeKind::Inside,
                );
            } else {
                let k = heads.iter().filter(|(h, _)| h.center().y < y).count();
                let line_y = heads
                    .get(k)
                    .map(|(h, _)| h.top())
                    .or_else(|| heads.last().map(|(h, _)| h.bottom()))
                    .unwrap_or(y);
                ui.painter().hline(
                    (x.min + 12.0)..=(x.max - 12.0),
                    line_y,
                    Stroke::new(2.0, p.accent),
                );
            }
        }
        if let Some((from, y)) = dropped {
            if let Some((_, g)) = gheads.iter().find(|(r, _)| r.y_range().contains(y)) {
                ev.push(ShellEv::ToGroup(from, *g));
            } else {
                let k = heads.iter().filter(|(h, _)| h.center().y < y).count();
                let before = heads.get(k).map(|(_, t)| *t);
                if before != Some(from) {
                    ev.push(ShellEv::Place { from, before });
                }
            }
        }
    }

    /// Settings · notifications · theme · the GitHub account.
    fn side_foot(&mut self, ui: &mut egui::Ui, ev: &mut Vec<ShellEv>) {
        let ctx = ui.ctx().clone();
        if nav::icon_button(ui, "gear", 0, self.settings.open, 30.0)
            .on_hover_text(format!("Settings   {}", theme::shortcut(",")))
            .clicked()
        {
            self.settings.open = !self.settings.open;
        }
        let reviews = self.inbox.review_count();
        let popup_id = egui::Id::unique("bell_popup");
        let open = egui::Popup::is_id_open(&ctx, popup_id);
        let bell = nav::icon_button(ui, "bell", reviews + self.shell.unread, open, 30.0)
            .on_hover_text(if reviews > 0 {
                format!("{reviews} pull request(s) wait for your review · notifications")
            } else {
                "Notifications".to_string()
            });
        let mut act = None;
        egui::Popup::menu(&bell)
            .id(popup_id)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| {
                act = shell::bell_popup(ui, &mut self.shell, reviews);
            });
        match act {
            Some(shell::BellAct::Inbox) => self.go_tasks(Some(0), &ctx),
            Some(shell::BellAct::Settings) => {
                self.settings.show(super::settings::Page::Notifications)
            }
            None => {}
        }
        let (icon, tip) = if self.dark {
            ("sun", "Light theme")
        } else {
            ("moon", "Dark theme")
        };
        if nav::icon_button(ui, icon, 0, false, 30.0)
            .on_hover_text(tip)
            .clicked()
        {
            ev.push(ShellEv::Theme);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let login = self.github.login().map(String::from);
            let r = nav::avatar(ui, login.as_deref(), self.github.has_problem());
            let r = r.on_hover_text(match &login {
                Some(l) => format!("GitHub: {l}"),
                None => "Connect a GitHub account".into(),
            });
            if login.is_none() {
                if r.clicked() {
                    self.github.open_signin();
                }
            } else {
                egui::Popup::menu(&r)
                    .align(egui::RectAlign::TOP_END)
                    .show(|ui| match self.github.account_menu(ui) {
                        Some(crate::account::MenuAction::OpenRemote) => {
                            self.open_launcher();
                            self.launcher.mode = crate::tabs::LauncherMode::Remote;
                        }
                        Some(crate::account::MenuAction::SignIn) => self.github.open_signin(),
                        None => {}
                    });
            }
        });
    }

    // ------------------------------------------------------------------ tab strip

    /// The shown project's tabs (its open chats and pages) and New chat; Home's pages get one
    /// tab of their own.
    pub(super) fn tab_bar_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws], place: Place) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        ui.painter().hline(
            full.x_range(),
            full.bottom() - 0.5,
            Stroke::new(1.0, p.border),
        );
        let mut ev = Vec::new();
        let row = egui::UiBuilder::new()
            .max_rect(full)
            .layout(egui::Layout::left_to_right(egui::Align::Max));
        ui.scope_builder(row, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(8.0);
            match place {
                Place::Project(i, item) => {
                    let key = self.tabs[i].path.display().to_string();
                    let agents = &self.agents;
                    self.nav.entry(&key).prune(|id| agents.has(id));
                    let pn = self.nav.get(&key);
                    let shown = Tab::of(item);
                    for tab in pn.tabs.iter().copied() {
                        let (lead, label) = match tab {
                            Tab::Chat(id) => match ws.iter().find(|w| w.id == id) {
                                Some(w) => (Lead::Chat(w.group, failed(w)), w.title.clone()),
                                None => (Lead::Icon("spark"), "Chat".to_string()),
                            },
                            t => (Lead::Icon(t.icon()), t.label().to_string()),
                        };
                        let id = egui::Id::unique(("shell_tab", &key, tab));
                        let r = nav::tab(ui, id, lead, &label, tab == shown, true);
                        if r.close {
                            ev.push(ShellEv::CloseTab(i, tab));
                        } else if r.click.clicked() {
                            ev.push(ShellEv::Go(Place::Project(i, pn.item_of(tab))));
                        }
                    }
                    let path = self.tabs[i].path.clone();
                    ui.add_space(4.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if nav::icon_button(ui, "plus", 0, false, 26.0)
                            .on_hover_text(format!(
                                "New chat   {}",
                                shell::new_workspace_shortcut()
                            ))
                            .clicked()
                        {
                            ev.push(ShellEv::NewChat(Some(path)));
                        }
                        // the project's pages, always at hand on the right
                        let t = &self.tabs[i];
                        let changes = t.status.staged.len() + t.status.unstaged.len();
                        let n = changes.to_string();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            ui.add_space(8.0);
                            let pages = [
                                (Tab::Files, "folder", "Files", "The project's files"),
                                (
                                    Tab::Tasks,
                                    "tasks",
                                    "Tasks",
                                    "ClickUp · GitHub · Linear tasks of this project",
                                ),
                                (
                                    Tab::Git,
                                    "branch",
                                    "Git",
                                    "Changes, history, branches, pull requests, CI",
                                ),
                            ];
                            for (tab, icon, label, tip) in pages {
                                let right = if tab == Tab::Git && changes > 0 {
                                    Right::Badge(&n)
                                } else {
                                    Right::None
                                };
                                // icons; the one shown says its name
                                let on = shown == tab;
                                let text = if on { label } else { "" };
                                if nav::sub_tab(ui, icon, text, right, on)
                                    .on_hover_text(format!("{label} — {tip}"))
                                    .clicked()
                                {
                                    ev.push(ShellEv::Go(Place::Project(i, pn.item_of(tab))));
                                }
                            }
                        });
                    });
                }
                Place::Home(h) => {
                    let (icon, label) = match h {
                        HomeItem::Board
                        | HomeItem::NeedsYou
                        | HomeItem::Working
                        | HomeItem::Ready => ("inbox", "Inbox"),
                        HomeItem::ClickUp | HomeItem::Linear | HomeItem::GitHubInbox => {
                            ("tasks", "Tasks")
                        }
                        HomeItem::Automations => ("timer", "Automations"),
                        HomeItem::Overview => ("home", "Overview"),
                        HomeItem::Dashboard => ("gauge", "Dashboard"),
                    };
                    nav::tab(
                        ui,
                        egui::Id::unique("shell_home_tab"),
                        Lead::Icon(icon),
                        label,
                        true,
                        false,
                    );
                }
                Place::Projects => {
                    nav::tab(
                        ui,
                        egui::Id::unique("shell_projects_tab"),
                        Lead::Icon("folder"),
                        "Projects",
                        true,
                        false,
                    );
                }
            }
        });
        for e in ev {
            self.apply_shell_event(e, &ctx);
        }
    }

    // ------------------------------------------------------------------ status bar

    /// Along the bottom: the shown project's branch, sync, changes, runs and CI on the left;
    /// the running job, chats working, the update and AI usage on the right.
    pub(super) fn status_bar_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        actions: &mut Vec<Action>,
    ) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        ui.painter()
            .hline(full.x_range(), full.top() + 0.5, Stroke::new(1.0, p.border));
        let mut ev = Vec::new();
        // right first: it decides how much room the left gets
        let mut right_w = 0.0;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(full.shrink2(vec2(8.0, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (text, used) in self.usage.chip_parts(false) {
                    let color = match used {
                        Some(u) if u >= 90.0 => p.red,
                        Some(u) if u >= 70.0 => p.yellow,
                        _ => p.accent_hover,
                    };
                    if nav::status_item(ui, Some("gauge"), &text, color)
                        .on_hover_text("AI usage — open the details")
                        .clicked()
                    {
                        self.usage.open = true;
                    }
                }
                if let Some((v, page)) = self
                    .update
                    .as_ref()
                    .map(|r| (r.version().to_string(), r.page()))
                {
                    let install = self.updater.install().clone();
                    let (icon, label, hover, _) =
                        update_button_text(&self.updater.stage, &v, &install);
                    let r = nav::status_item(ui, Some(icon), &format!("{label} · v{v}"), p.accent)
                        .on_hover_text(hover);
                    if r.clicked() {
                        self.update_clicked(&ctx);
                    }
                    r.context_menu(|ui| {
                        if ui.button(format!("What's new in {v}")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&page));
                            ui.close();
                        }
                    });
                }
                // chats ready for review: the next one, one after another
                let mut ready: Vec<&Ws> =
                    ws.iter().filter(|w| w.group == ChatGroup::Ready).collect();
                ready.sort_by_key(|w| (w.since.unwrap_or(0), w.id));
                if !ready.is_empty() {
                    let now = match place {
                        Place::Project(_, Item::Chat(id)) => ready.iter().position(|w| w.id == id),
                        _ => None,
                    };
                    let next = ready[now.map_or(0, |k| (k + 1) % ready.len())];
                    let label = match (ready.len(), now) {
                        (1, Some(_)) => "ready for review".to_string(),
                        (n, Some(_)) => format!("next of {n} ready ›"),
                        (n, None) => format!("{n} ready ›"),
                    };
                    if nav::status_item(ui, Some("ccheck"), &label, p.accent_hover)
                        .on_hover_text(format!(
                            "Chats done and waiting for your review — next: {}",
                            next.title
                        ))
                        .clicked()
                    {
                        ev.push(ShellEv::Chat(next.repo.clone(), next.id));
                    }
                }
                let working = ws.iter().filter(|w| w.group == ChatGroup::Working).count();
                if working > 0
                    && nav::status_item(ui, Some("●"), &format!("{working} working"), p.green)
                        .on_hover_text("Agent chats working now")
                        .clicked()
                {
                    ev.push(ShellEv::Go(Place::Home(HomeItem::Working)));
                }
                // the git job: what it does, how long, what waits — then ✓ / ✕ for a moment
                if let Some(r) = &self.running {
                    let mut text = shell::doing_text(r);
                    if text.chars().count() > 40 {
                        text = format!("{}…", text.chars().take(39).collect::<String>());
                    }
                    let secs = self.running_since.map_or(0, |t| t.elapsed().as_secs());
                    if secs >= 3 {
                        text.push_str(&format!(" {secs}s"));
                    }
                    if !self.queue.is_empty() {
                        text.push_str(&format!(" · {} waiting", self.queue.len()));
                    }
                    shell::job_pill(ui, &text, p.accent_hover, true, 1.0).on_hover_text(r);
                } else if let Some((t, ok, at)) = &self.last_job {
                    let age = at.elapsed().as_secs_f32();
                    if age < 3.0 {
                        let fade = if age < 2.0 { 1.0 } else { 3.0 - age };
                        let (text, color) = if *ok {
                            (format!("✓ {t} done"), p.green)
                        } else {
                            (format!("✕ {t} failed"), p.red)
                        };
                        shell::job_pill(ui, &text, color, false, fade);
                        ctx.request_repaint();
                    }
                }
                right_w = full.right() - ui.min_rect().left();
            },
        );
        let Place::Project(i, _) = place else {
            for e in ev {
                self.apply_shell_event(e, &ctx);
            }
            return;
        };
        let left = Rect::from_min_max(
            pos2(full.left() + 6.0, full.top()),
            pos2(
                (full.right() - right_w - 12.0).max(full.left() + 60.0),
                full.bottom(),
            ),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.set_clip_rect(left);
                ui.spacing_mut().item_spacing.x = 2.0;
                self.status_left(ui, i, actions, &mut ev);
            },
        );
        for e in ev {
            self.apply_shell_event(e, &ctx);
        }
    }

    /// The project's part of the status bar.
    fn status_left(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        actions: &mut Vec<Action>,
        ev: &mut Vec<ShellEv>,
    ) {
        let p = theme::pal(ui);
        let t = &self.tabs[i];
        let branch = if t.refs.head_detached {
            t.refs
                .head_oid
                .map(|o| o.to_string()[..7].to_string())
                .unwrap_or_else(|| "detached".into())
        } else {
            t.refs
                .head_name
                .clone()
                .unwrap_or_else(|| "no branch".into())
        };
        let (ahead, behind) = t.head_branch().map_or((0, 0), |b| (b.ahead, b.behind));
        let changes = t.status.staged.len() + t.status.unstaged.len();
        let path = t.path.clone();
        let (_, sync, fetched) = self.sync_status(i);
        let r = nav::status_item(ui, Some("branch"), &branch, p.subtext).on_hover_text(format!(
            "{sync}{}\nClick to switch branch",
            if fetched.is_empty() {
                String::new()
            } else {
                format!(" · {fetched}")
            }
        ));
        egui::Popup::menu(&r)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.branch_popup(ui, i, actions));
        if behind > 0
            && nav::status_item(ui, Some("down"), &behind.to_string(), p.yellow)
                .on_hover_text(format!("{behind} to pull — click to pull"))
                .clicked()
        {
            actions.push(Action::Dialog(Dialog::Pull { rebase: false }));
        }
        if ahead > 0
            && nav::status_item(ui, Some("up"), &ahead.to_string(), p.accent)
                .on_hover_text(format!("{ahead} to push — click to push"))
                .clicked()
        {
            actions.push(Action::Dialog(push_dialog_for(&self.tabs[i])));
        }
        // one click: pull what's new, then push yours (while it runs: what it does)
        let syncing = self.tabs[i]
            .jobs
            .iter()
            .find(|t| ["Sync", "Pull", "Push"].iter().any(|w| t.starts_with(w)))
            .cloned();
        if let Some(j) = &syncing {
            nav::status_item(ui, Some("refresh"), &shell::doing_text(j), p.faint).on_hover_text(j);
        }
        if syncing.is_none()
            && (ahead > 0 || behind > 0)
            && nav::status_item(ui, Some("refresh"), "Sync", p.accent_hover)
                .on_hover_text(match (behind, ahead) {
                    (0, a) => format!("Push your {a} commit(s)"),
                    (b, 0) => format!("Pull {b} new commit(s)"),
                    (b, a) => format!(
                        "Pull {b} new commit(s), then push your {a} — one click (a conflict stops it before the push)"
                    ),
                })
                .clicked()
        {
            actions.push(Action::Run(crate::git::Op::Sync {
                pull: behind > 0,
                push: ahead > 0,
            }));
        }
        if changes > 0
            && nav::status_item(ui, Some("changes"), &format!("{changes} changed"), p.yellow)
                .on_hover_text("Uncommitted changes in the project's folder — Git")
                .clicked()
        {
            ev.push(ShellEv::Go(Place::Project(i, Item::Changes)));
        }
        // runs: the live scripts with their address, else Run ▸
        let sessions = self.tabs[i].run.sessions();
        let live: Vec<_> = sessions
            .iter()
            .filter(|s| s.alive && s.command.is_some())
            .collect();
        for s in &live {
            let text = match s.url.as_deref() {
                Some(u) => format!("{} · {}", s.title, super::chrome::short_url(u)),
                None => s.title.clone(),
            };
            let r = nav::status_item(ui, Some("●"), &text, p.green).on_hover_text(match &s.url {
                Some(u) => format!("Running — click to show it · right-click to open {u}"),
                None => "Running — click to show it".into(),
            });
            if r.clicked() {
                ev.push(ShellEv::Focus(s.index));
            }
            if let Some(u) = s.url.clone() {
                r.context_menu(|ui| {
                    if ui.button(format!("Open {u}")).clicked() {
                        ev.push(ShellEv::Url(u.clone()));
                        ui.close();
                    }
                });
            }
        }
        let r = nav::status_item(ui, Some("play"), "Run", p.subtext)
            .on_hover_text("The project's scripts and terminals — click to show / hide the run panel, right-click for every script");
        if r.clicked() {
            ev.push(ShellEv::ToggleRun);
        }
        r.context_menu(|ui| {
            if let Some((title, cmd)) = crate::runner::menu(ui, &mut self.tabs[i].run, &path) {
                match cmd {
                    Some(c) => ev.push(ShellEv::RunTask(title, c)),
                    None => ev.push(ShellEv::NewTerminal),
                }
            }
        });
        // CI of HEAD on GitHub
        if let Some(ci) = self.head_ci(i) {
            let (text, color) = match ci {
                Ci::Passed => ("CI passed", p.green),
                Ci::Failed => ("CI failing", p.red),
                Ci::Running => ("CI running", p.yellow),
            };
            if nav::status_item(ui, Some("●"), text, color)
                .on_hover_text(format!("GitHub Actions on {branch}"))
                .clicked()
            {
                ev.push(ShellEv::Go(Place::Project(i, Item::Ci)));
            }
        }
    }

    // ------------------------------------------------------------------ events

    fn apply_shell_event(&mut self, e: ShellEv, ctx: &egui::Context) {
        let i = self.active;
        match e {
            ShellEv::Go(p) => self.go(p, ctx),
            ShellEv::Palette => self.open_palette(ctx),
            ShellEv::Tasks => {
                let in_project = !self.tabs.is_empty() && !self.show_home && !self.show_launcher;
                if in_project {
                    self.go(Place::Project(i, Item::Tasks), ctx);
                } else {
                    self.go_tasks(None, ctx);
                }
            }
            ShellEv::NewChat(repo) => self.new_workspace(repo),
            ShellEv::Select(k) => self.select_tab(k),
            ShellEv::Main(path) => self.go_main(&path, ctx),
            ShellEv::CloseTab(k, tab) => self.close_shell_tab(k, tab, ctx),
            ShellEv::Project(k, m) => {
                let Some(path) = self.tabs.get(k).map(|t| t.path.clone()) else {
                    return;
                };
                match m {
                    nav::RailMenu::Close => self.close_tab(k),
                    nav::RailMenu::Reveal => crate::tabs::reveal_in_file_manager(&path),
                    nav::RailMenu::Editor => {
                        if let Err(e) = crate::desktop::open_in_editor(&path, None, None) {
                            self.notify(e, false);
                        }
                    }
                    nav::RailMenu::TerminalApp => {
                        if let Err(e) = crate::desktop::open_terminal_app(&path) {
                            self.notify(e, false);
                        }
                    }
                    nav::RailMenu::CopyPath => ctx.copy_text(path.display().to_string()),
                }
            }
            ShellEv::Rename(k, id) => {
                self.agents.start_rename(id);
                self.go(Place::Project(k, Item::Chat(id)), ctx);
            }
            ShellEv::Hide(id) => {
                // the chat shown goes: the project's board instead
                if let Place::Project(k, Item::Chat(c)) = self.place(ctx) {
                    if c == id {
                        self.go(Place::Project(k, Item::Board), ctx);
                    }
                }
                self.nav.hide(id);
                self.notify(
                    "Chat hidden from the sidebar — it's still on the board and in Inbox".into(),
                    true,
                );
            }
            ShellEv::ClearDone(repo) => {
                let ids = self.agents.done_ids(&repo);
                match self.agents.remove_done_action(&ids) {
                    Some(a) => self.apply_agent_actions(vec![a]),
                    None => self.notify(
                        "Nothing to clear — merged chats with changes that aren't merged stay"
                            .into(),
                        false,
                    ),
                }
            }
            ShellEv::Delete(id) => {
                if let Some(a) = self.agents.delete_action(id) {
                    self.apply_agent_actions(vec![a]);
                }
            }
            ShellEv::Place { from, before } => {
                if from >= self.tabs.len() {
                    return;
                }
                // it joins the group of the project it lands before (at the end: the last one's)
                let next = before.or(self.tabs.len().checked_sub(1));
                let group = next
                    .and_then(|k| self.tabs.get(k))
                    .and_then(|t| self.nav.group_of(&t.path.display().to_string()));
                let key = self.tabs[from].path.display().to_string();
                self.nav.move_to_group(&key, group);
                let keep = self.active_id();
                let t = self.tabs.remove(from);
                let at = match before {
                    Some(b) if b > from => b - 1,
                    Some(b) => b,
                    None => self.tabs.len(),
                };
                self.tabs.insert(at.min(self.tabs.len()), t);
                self.set_active_id(keep);
                self.keep_tabs_grouped();
            }
            ShellEv::ToGroup(k, group) => {
                if let Some(t) = self.tabs.get(k) {
                    let key = t.path.display().to_string();
                    self.nav.move_to_group(&key, group);
                    if let Some(g) = group.and_then(|g| self.nav.groups.get_mut(g)) {
                        g.collapsed = false;
                    }
                    self.keep_tabs_grouped();
                }
            }
            ShellEv::NewGroup(k) => {
                self.navui.group_edit = Some(super::chrome::GroupEdit {
                    group: None,
                    name: String::new(),
                    project: k
                        .and_then(|k| self.tabs.get(k))
                        .map(|t| t.path.display().to_string()),
                    focus: true,
                });
            }
            ShellEv::RenameGroup(k) => {
                if let Some(g) = self.nav.groups.get(k) {
                    self.navui.group_edit = Some(super::chrome::GroupEdit {
                        group: Some(k),
                        name: g.name.clone(),
                        project: None,
                        focus: true,
                    });
                }
            }
            ShellEv::FoldGroup(k) => {
                if let Some(g) = self.nav.groups.get_mut(k) {
                    g.collapsed = !g.collapsed;
                }
            }
            ShellEv::GroupColor(k, c) => {
                if let Some(g) = self.nav.groups.get_mut(k) {
                    g.color = c;
                }
            }
            ShellEv::DeleteGroup(k) => {
                self.nav.remove_group(k);
                self.keep_tabs_grouped();
            }
            ShellEv::Pin(id) => self.nav.toggle_pin(id),
            ShellEv::Chat(repo, id) => self.go_chat(&repo, id, ctx),
            ShellEv::MoreChats(key) => {
                if !self.navui.side_more.remove(&key) {
                    self.navui.side_more.insert(key);
                }
            }
            ShellEv::ToggleRun => {
                let mut err = None;
                if let Some(t) = self.tabs.get_mut(i) {
                    t.run.open = !t.run.open;
                    if t.run.open && t.run.is_empty() {
                        let dir = t.path.clone();
                        err = t.run.start(&dir, ctx, "Terminal", None).err();
                    }
                }
                if let Some(e) = err {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            ShellEv::RunTask(title, cmd) => {
                let mut err = None;
                if let Some(t) = self.tabs.get_mut(i) {
                    let dir = t.path.clone();
                    err = t.run.focus_or_start(&dir, ctx, &title, &cmd).err();
                    t.run.open = true;
                }
                if let Some(e) = err {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            ShellEv::NewTerminal => {
                let mut err = None;
                if let Some(t) = self.tabs.get_mut(i) {
                    let dir = t.path.clone();
                    err = t.run.start(&dir, ctx, "Terminal", None).err();
                    t.run.open = true;
                }
                if let Some(e) = err {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            ShellEv::Focus(k) => {
                if let Some(t) = self.tabs.get_mut(i) {
                    t.run.focus(k);
                    t.run.open = true;
                }
            }
            ShellEv::Url(u) => ctx.open_url(egui::OpenUrl::new_tab(u)),
            ShellEv::Theme => {
                self.dark = !self.dark;
                self.theme_system = false;
                self.apply_theme(ctx);
            }
        }
    }

    /// Projects sit together with their group (groups in their order, then the rest): the
    /// sidebar, the tab order and ⌘1…9 all follow it. Cheap when nothing moved.
    pub(super) fn keep_tabs_grouped(&mut self) {
        if self.nav.groups.is_empty() {
            return;
        }
        let rank = |t: &super::RepoTab| self.nav.group_rank(&t.path.display().to_string());
        if self.tabs.is_sorted_by_key(rank) {
            return;
        }
        let ranks: Vec<usize> = self.tabs.iter().map(rank).collect();
        let keep = self.active_id();
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        order.sort_by_key(|&k| ranks[k]); // stable: keeps the order inside a group
        let mut old: Vec<Option<super::RepoTab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order.into_iter().filter_map(|k| old[k].take()).collect();
        self.set_active_id(keep);
    }

    /// The New group / Rename group window.
    fn group_window(&mut self, ctx: &egui::Context) {
        let Some(mut edit) = self.navui.group_edit.take() else {
            return;
        };
        let mut keep = true;
        let mut done = false;
        let title = if edit.group.is_some() {
            "Rename group"
        } else {
            "New project group"
        };
        egui::Modal::new(egui::Id::unique("group_edit")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(egui::RichText::new(title).size(15.0).strong());
            ui.add_space(8.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut edit.name)
                    .hint_text("e.g. Foxa, Personal, Clients")
                    .desired_width(f32::INFINITY),
            );
            if edit.focus {
                r.request_focus();
                edit.focus = false;
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = !edit.name.trim().is_empty();
                if ui
                    .add_enabled(
                        ok,
                        egui::Button::new(if edit.group.is_some() {
                            "Rename"
                        } else {
                            "Create"
                        }),
                    )
                    .clicked()
                    || (ok && enter)
                {
                    done = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    keep = false;
                }
            });
        });
        if done {
            match edit.group {
                Some(k) => {
                    if let Some(g) = self.nav.groups.get_mut(k) {
                        g.name = edit.name.trim().to_string();
                    }
                }
                None => {
                    let k = self.nav.add_group(&edit.name);
                    if let Some(p) = &edit.project {
                        self.nav.move_to_group(p, Some(k));
                    }
                    self.keep_tabs_grouped();
                }
            }
            return;
        }
        if keep {
            self.navui.group_edit = Some(edit);
        }
    }

    /// × on a tab: it closes; when it was shown, its neighbour shows (none left: the board).
    fn close_shell_tab(&mut self, i: usize, tab: Tab, ctx: &egui::Context) {
        let Some(key) = self.tabs.get(i).map(|t| t.path.display().to_string()) else {
            return;
        };
        let shown =
            matches!(self.place(ctx), Place::Project(a, item) if a == i && Tab::of(item) == tab);
        let next = self.nav.entry(&key).close(tab, shown);
        if !shown {
            return;
        }
        let item = match next {
            Some(t) => self.nav.get(&key).item_of(t),
            None => Item::Board,
        };
        self.go(Place::Project(i, item), ctx);
    }
}

/// A chat's right-click menu in the tree.
fn chat_menu(ui: &mut egui::Ui, i: usize, id: u64, pinned: bool, ev: &mut Vec<ShellEv>) {
    ui.set_min_width(200.0);
    if ui.button("Open").clicked() {
        ev.push(ShellEv::Go(Place::Project(i, Item::Chat(id))));
        ui.close();
    }
    if ui
        .button(if pinned { "Unpin" } else { "Pin to the top" })
        .clicked()
    {
        ev.push(ShellEv::Pin(id));
        ui.close();
    }
    if ui.button("Rename…").clicked() {
        ev.push(ShellEv::Rename(i, id));
        ui.close();
    }
    if ui
        .button("Hide from the sidebar")
        .on_hover_text("It stays on the board and in Inbox; opening it shows it here again")
        .clicked()
    {
        ev.push(ShellEv::Hide(id));
        ui.close();
    }
    ui.separator();
    if ui
        .button(egui::RichText::new("Delete chat").color(theme::pal(ui).red))
        .on_hover_text(
            "Deletes the chat with its copy of the project and its branch — at once when nothing \
             would be lost, it asks first when there's work that isn't merged. ⌘K still finds \
             the conversation.",
        )
        .clicked()
    {
        ev.push(ShellEv::Delete(id));
        ui.close();
    }
}

/// A project's right-click menu in the tree.
fn project_menu(
    ui: &mut egui::Ui,
    i: usize,
    path: &std::path::Path,
    groups: &[nm::ProjectGroup],
    in_group: Option<usize>,
    ev: &mut Vec<ShellEv>,
) {
    ui.set_min_width(220.0);
    if ui
        .button(format!("New chat   ({})", shell::new_workspace_shortcut()))
        .clicked()
    {
        ev.push(ShellEv::NewChat(Some(path.to_path_buf())));
        ui.close();
    }
    ui.menu_button("Move to group", |ui| {
        ui.set_min_width(180.0);
        for (k, g) in groups.iter().enumerate() {
            let on = in_group == Some(k);
            if ui.selectable_label(on, &g.name).clicked() {
                ev.push(ShellEv::ToGroup(i, Some(k)));
                ui.close();
            }
        }
        if !groups.is_empty() {
            if in_group.is_some() && ui.button("No group").clicked() {
                ev.push(ShellEv::ToGroup(i, None));
                ui.close();
            }
            ui.separator();
        }
        if ui.button("New group…").clicked() {
            ev.push(ShellEv::NewGroup(Some(i)));
            ui.close();
        }
    });
    if ui.button("Git — changes, history, branches").clicked() {
        ev.push(ShellEv::Main(path.to_path_buf()));
        ui.close();
    }
    ui.separator();
    let editor = crate::desktop::editor()
        .map(|e| format!("Open in {}", e.0))
        .unwrap_or_else(|| "Open in editor".into());
    for (label, m) in [
        (editor.as_str(), nav::RailMenu::Editor),
        ("Open in Terminal app", nav::RailMenu::TerminalApp),
        ("Show in file manager", nav::RailMenu::Reveal),
        ("Copy path", nav::RailMenu::CopyPath),
    ] {
        if ui.button(label).clicked() {
            ev.push(ShellEv::Project(i, m));
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Close project").clicked() {
        ev.push(ShellEv::Project(i, nav::RailMenu::Close));
        ui.close();
    }
}

/// A group header's right-click menu.
fn group_menu(ui: &mut egui::Ui, k: usize, color: usize, ev: &mut Vec<ShellEv>) {
    ui.set_min_width(180.0);
    if ui.button("Rename…").clicked() {
        ev.push(ShellEv::RenameGroup(k));
        ui.close();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (c, (r, g, b)) in nm::GROUP_COLORS.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::click());
            ui.painter()
                .circle_filled(rect.center(), 7.0, egui::Color32::from_rgb(*r, *g, *b));
            if c == color {
                ui.painter().circle_stroke(
                    rect.center(),
                    8.5,
                    Stroke::new(1.5, theme::pal(ui).text_strong),
                );
            }
            if resp.clicked() {
                ev.push(ShellEv::GroupColor(k, c));
                ui.close();
            }
        }
    });
    if ui.button("New group…").clicked() {
        ev.push(ShellEv::NewGroup(None));
        ui.close();
    }
    ui.separator();
    if ui
        .button("Delete group")
        .on_hover_text("Its projects stay — out of any group")
        .clicked()
    {
        ev.push(ShellEv::DeleteGroup(k));
        ui.close();
    }
}
