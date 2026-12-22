//! Navigation from the app's side: what's on screen as a [`Place`] (Home's pages, or a project
//! and the place shown in it), `go` / `jump` / `go_*`, the last place per project; the popups the
//! shell shares (the projects menu, the branch switcher) and the sync text; and the pages that
//! live here: the Git tab's left column (`git_side`) and its Changes / History header, Code →
//! Files, a project's Tasks. The shell around the pages (sidebar, tabs, status bar) is
//! `sidebar.rs`.

use super::{push_dialog_for, Action, Dialog, FoxGitApp, View};
// the demo chats' states (debug builds)
#[cfg_attr(not(debug_assertions), allow(unused_imports))]
use crate::agents::overview::{Group as ChatGroup, Ws};
use crate::git::Op;
use crate::home::Ci;
use crate::hub::Section;
use crate::nav::model::{self as nm, HomeItem, Item, Jump, Place};
use crate::nav::{self, Right};
use crate::shell::model;
use crate::tabs::{self, LauncherMode};
use crate::theme;
use eframe::egui;
use egui::{vec2, RichText};
use std::path::{Path, PathBuf};

/// Navigation state that lives for the session (the saved part is `FoxGitApp::nav`).
#[derive(Default)]
pub struct NavUi {
    /// The Home entry shown while Home is selected.
    pub home_item: HomeItem,
    /// A project's Tasks page: its source tab and ticks.
    pub tasks: crate::home::tasks::TasksState,
    /// The branch switcher's filter.
    branch_filter: String,
    /// The New chat page's message box.
    pub new_chat: crate::home::Composer,
    /// Chats' branches on the remote (PR & CI tab): (read at, pushed, commit CI ran on).
    pub chat_git: std::collections::HashMap<u64, (std::time::Instant, bool, Option<String>)>,
    /// Dev only: how demos show chats (working, asking, ready, merged) — nothing really runs.
    #[cfg(debug_assertions)]
    pub demo_chats: Vec<DemoChat>,
    /// Dev only: a made-up GitHub repository for the demo projects.
    #[cfg(debug_assertions)]
    pub demo_github: bool,
    /// The jump bar's chat search and a discarded chat's transcript (`app/chatsearch.rs`).
    pub chat_search: crate::agents::chatsearch::Search,
    /// The chat open in the Dashboard's dialog (`app/homepage.rs::peek_ui`).
    pub peek: Option<(PathBuf, u64)>,
    /// Projects whose whole chat list is unfolded in the sidebar (else the first few).
    pub side_more: std::collections::HashSet<String>,
    /// The New group / Rename group window of the sidebar.
    pub group_edit: Option<GroupEdit>,
    /// The jump bar's query the "Ask in <project>" rows were made for.
    pub ask_query: String,
}

/// Naming a project group: a new one (with the project it was asked for) or a rename.
pub struct GroupEdit {
    /// Some(k) = rename group k; None = a new group.
    pub group: Option<usize>,
    pub name: String,
    /// The project that goes into the new group.
    pub project: Option<String>,
    pub focus: bool,
}

/// Dev only: a chat's state in a demo.
#[cfg(debug_assertions)]
#[derive(Clone)]
pub struct DemoChat {
    pub id: u64,
    pub group: ChatGroup,
    pub step: Option<(usize, usize)>,
    pub secs: Option<u64>,
    pub files: usize,
    pub why: &'static str,
    /// Background tasks it runs (the Dashboard's badge and pulse).
    pub bg: usize,
}

impl NavUi {
    /// Dev only: demos show chats in made-up states.
    #[cfg(debug_assertions)]
    pub fn patch_demo(&self, ws: &mut [Ws]) {
        for d in &self.demo_chats {
            if let Some(w) = ws.iter_mut().find(|w| w.id == d.id) {
                w.group = d.group;
                w.step = d.step;
                w.secs = d.secs;
                w.files = d.files;
                w.bg = d.bg;
                // waiting / done a little while ago (each chat its own time)
                // (from a fixed moment, like a real chat's: it doesn't move with the clock)
                static AT: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
                let at = *AT.get_or_init(|| chrono::Utc::now().timestamp());
                w.since =
                    (d.group != ChatGroup::Working).then(|| at - 72 - (d.id as i64 % 5) * 181);
                if !d.why.is_empty() {
                    w.why = d.why.to_string();
                }
            }
        }
    }
}

impl FoxGitApp {
    // ------------------------------------------------------------------ navigation

    /// What's on screen: Home (an entry of its menu), the Projects pages, or the active project
    /// and the item of its menu — read from the pages' own state, so every way of getting
    /// somewhere (palette, demos, links) shows up in the menu.
    pub(super) fn place(&self, ctx: &egui::Context) -> Place {
        if self.show_launcher {
            return match self.launcher.mode {
                LauncherMode::Inbox => {
                    Place::Home(HomeItem::from_source(crate::linear::shown_source(ctx)))
                }
                _ => Place::Projects,
            };
        }
        if self.show_home || self.tabs.is_empty() {
            return Place::Home(self.navui.home_item);
        }
        let i = self.active;
        let t = &self.tabs[i];
        let item = match t.view {
            View::FileStatus => Item::Changes,
            View::History => Item::History,
            View::Agents => match t.agent_chat.filter(|id| self.agents.has(*id)) {
                Some(id) => Item::Chat(id),
                None if crate::agents::automations::page_open(ctx) => Item::Automations,
                None => Item::Board,
            },
            View::GitHub => match self.hub.section(&t.path) {
                Section::Pulls => Item::Pulls,
                Section::Issues => Item::Issues,
                Section::Actions => Item::Actions,
                Section::Ci => Item::Ci,
                Section::Releases => Item::Releases,
            },
            View::Search => Item::Search,
            View::Files => Item::Files,
            View::Tasks => Item::Tasks,
            View::NewChat => Item::NewChat,
        };
        Place::Project(i, item)
    }

    /// Go somewhere.
    pub(super) fn go(&mut self, place: Place, ctx: &egui::Context) {
        match place {
            Place::Home(h) => {
                if let Some(s) = h.task_source() {
                    return self.go_tasks(Some(s), ctx);
                }
                self.navui.home_item = h;
                self.show_home = true;
                self.show_launcher = false;
                crate::agents::automations::set_page_open(ctx, h == HomeItem::Automations);
            }
            Place::Projects => {
                self.open_launcher();
                self.launcher.mode = LauncherMode::Local;
            }
            Place::Project(i, item) => {
                if i >= self.tabs.len() {
                    return;
                }
                self.select_tab(i);
                self.apply_item(i, item, Some(ctx));
            }
        }
    }

    /// Put tab `i` on `item` (without selecting it).
    fn apply_item(&mut self, i: usize, item: Item, ctx: Option<&egui::Context>) {
        let path = self.tabs[i].path.clone();
        let has_chat = |id: u64| self.agents.has(id);
        let item = match item {
            Item::Chat(id) if !has_chat(id) => Item::Board,
            x => x,
        };
        let t = &mut self.tabs[i];
        match item {
            Item::Chat(id) => {
                t.view = View::Agents;
                t.agent_chat = Some(id);
            }
            Item::Board | Item::Automations => {
                t.view = View::Agents;
                t.agent_chat = None;
            }
            Item::Changes => t.view = View::FileStatus,
            Item::History => t.view = View::History,
            Item::Pulls | Item::Issues | Item::Actions | Item::Ci | Item::Releases => {
                t.view = View::GitHub;
                self.hub.show_section(
                    &path,
                    match item {
                        Item::Pulls => Section::Pulls,
                        Item::Issues => Section::Issues,
                        Item::Actions => Section::Actions,
                        Item::Ci => Section::Ci,
                        _ => Section::Releases,
                    },
                );
            }
            Item::Files => t.view = View::Files,
            Item::Search => {
                t.view = View::Search;
                t.find.focus();
            }
            Item::Tasks => t.view = View::Tasks,
            Item::NewChat => t.view = View::NewChat,
        }
        if let Some(ctx) = ctx {
            crate::agents::automations::set_page_open(ctx, item == Item::Automations);
        }
        self.nav.visit(&path.display().to_string(), item);
    }

    /// ⌘⇧H / A / G / U / F / I.
    pub(super) fn jump(&mut self, j: Jump, ctx: &egui::Context) {
        if j == Jump::Home || self.tabs.is_empty() {
            return self.go(Place::Home(HomeItem::Board), ctx);
        }
        let i = self.active;
        let key = self.tabs[i].path.display().to_string();
        match nm::jump_target(j, self.nav.get(&key).last) {
            Some(item) => self.go(Place::Project(i, item), ctx),
            None => self.go(Place::Home(HomeItem::Board), ctx),
        }
    }

    /// A project just opened: back where it was last time (the first time: its chats).
    pub(super) fn restore_place(&mut self, i: usize) {
        let Some(t) = self.tabs.get(i) else { return };
        let item = match self.nav.get(&t.path.display().to_string()).last {
            // the Automations page is a session thing: its board instead
            Some(Item::Automations) | None => Item::Board,
            Some(item) => item,
        };
        self.apply_item(i, item, None);
    }

    /// Once a frame: remember the project's place (its group opens with it).
    pub(super) fn remember_place(&mut self, place: Place) {
        if let Place::Project(i, item) = place {
            if let Some(t) = self.tabs.get(i) {
                let key = t.path.display().to_string();
                self.nav.visit(&key, item);
            }
        }
    }

    /// The Tasks pages of Home (the Projects launcher in Inbox mode), on a source when given
    /// (0 GitHub, 1 Linear, 2 ClickUp).
    pub(super) fn go_tasks(&mut self, source: Option<usize>, ctx: &egui::Context) {
        self.open_launcher();
        self.launcher.mode = LauncherMode::Inbox;
        if let Some(s) = source {
            crate::linear::show_source(ctx, s);
        }
        if crate::linear::shown_source(ctx) == 0 {
            self.inbox.refresh();
        }
    }

    /// A project's tab (opened when it isn't), selected.
    pub(super) fn tab_of(&mut self, repo: &Path) -> Option<usize> {
        let i = match self.tabs.iter().position(|t| model::same(&t.path, repo)) {
            Some(i) => i,
            None => {
                self.open_repo(repo);
                self.tabs.iter().position(|t| model::same(&t.path, repo))?
            }
        };
        self.select_tab(i);
        Some(i)
    }

    /// A project's own checkout → Git (Changes when there are some, else History).
    pub(super) fn go_main(&mut self, repo: &Path, ctx: &egui::Context) {
        if let Some(i) = self.tab_of(repo) {
            let item = if self.tabs[i].status.is_clean() {
                Item::History
            } else {
                Item::Changes
            };
            self.go(Place::Project(i, item), ctx);
        }
    }

    /// An agent chat, in its project.
    pub(super) fn go_chat(&mut self, repo: &Path, id: u64, ctx: &egui::Context) {
        if let Some(i) = self.tab_of(repo) {
            self.go(Place::Project(i, Item::Chat(id)), ctx);
        }
    }

    /// The board (or the Automations page) of a project (the current one by default).
    pub(super) fn go_board(&mut self, automations: bool, repo: Option<&Path>, ctx: &egui::Context) {
        let i = match repo {
            Some(r) => self.tab_of(r),
            None if self.tabs.is_empty() => None,
            None => Some(self.active),
        };
        if let Some(i) = i {
            let item = if automations {
                Item::Automations
            } else {
                Item::Board
            };
            self.go(Place::Project(i, item), ctx);
        }
    }

    /// New chat: the project's New chat page (the current project by default); its tab
    /// becomes the chat once it starts.
    pub(super) fn new_workspace(&mut self, repo: Option<PathBuf>) {
        let i = match repo {
            Some(r) => match self.tabs.iter().position(|t| model::same(&t.path, &r)) {
                Some(i) => Some(i),
                None => {
                    // not open yet: open it (Home stays on screen)
                    let home = self.show_home;
                    self.open_repo(&r);
                    self.show_home = home;
                    self.tabs.iter().position(|t| model::same(&t.path, &r))
                }
            },
            None => (!self.tabs.is_empty()).then_some(self.active),
        };
        let Some(i) = i else {
            if self.tabs.is_empty() {
                self.notify("Open a project first".into(), false);
            }
            return;
        };
        if self.tabs[i].repo.is_head_unborn() {
            self.notify(
                "Make a first commit before starting an agent — it works on a copy of your branch"
                    .into(),
                false,
            );
            return;
        }
        match crate::instance::CTX.get().cloned() {
            Some(ctx) => {
                self.go(Place::Project(i, Item::NewChat), &ctx);
                self.navui.new_chat.focus_box();
            }
            // no window yet (shouldn't happen): the dialog
            None => {
                let base = self.base_of(i);
                let (path, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                self.agents.open_new(&path, &name, &base, "");
            }
        }
    }

    /// Branch the chat starts from: the current branch (or commit when detached).
    pub(super) fn base_of(&self, i: usize) -> String {
        let tab = &self.tabs[i];
        if tab.refs.head_detached {
            tab.refs
                .head_oid
                .map(|o| o.to_string())
                .unwrap_or_else(|| "HEAD".into())
        } else {
            tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into())
        }
    }

    // ------------------------------------------------------------------ data

    /// The open projects (the jump bar's workspaces).
    pub(super) fn shell_projects(&self) -> Vec<model::Project> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| model::Project {
                path: t.path.clone(),
                name: t.name.clone(),
                tab: Some(i),
                branch: if t.refs.head_detached {
                    "detached HEAD".into()
                } else {
                    t.refs.head_name.clone().unwrap_or_default()
                },
                changes: t.status.staged.len() + t.status.unstaged.len(),
                active: i == self.active && !self.show_home && !self.show_launcher,
            })
            .collect()
    }

    /// CI state of tab `i`'s HEAD on GitHub (cached by the hub; `None` = unknown / no checks).
    pub(super) fn head_ci(&mut self, i: usize) -> Option<Ci> {
        let sha = self.tabs.get(i)?.refs.head_oid?.to_string();
        let info = self.hub_info(i);
        let (slug, token) = (info.slug?, info.token?);
        let checks = self.hub.commit_checks(&slug, &token, &sha)??;
        Ci::from_checks(&checks)
    }

    /// The projects' looks for cards (path, name, colour).
    pub(super) fn project_looks(&self) -> Vec<nav::board::ProjectLook> {
        self.tabs
            .iter()
            .zip(self.tab_colors())
            .map(|(t, c)| (t.path.clone(), t.name.clone(), c))
            .collect()
    }

    // ------------------------------------------------------------------ title bar

    /// Open the command palette / jump bar (and read the current project's files again when
    /// they're older than a minute — they're added when the thread is done).
    pub(super) fn open_palette(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.tabs.get(self.active) {
            let path = t.path.clone();
            self.shell.want_files(&path, ctx);
        }
        let items = self.palette_items();
        self.palette.open(items);
    }

    /// Once a frame: file lists back from their threads go into an open palette.
    pub(super) fn poll_shell(&mut self) {
        self.shell.poll();
        for repo in self.shell.take_fresh() {
            let current = self.tabs.get(self.active).is_some_and(|t| t.path == repo);
            if current && self.palette.is_open() {
                let items = super::commands::file_items(&repo, self.shell.files(&repo));
                self.palette.replace_group("File", items);
            }
        }
    }

    /// Switch, open, clone, close projects (the breadcrumb's project and the rail's `+`).
    pub(super) fn projects_menu(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        ui.set_min_width(240.0);
        if !self.tabs.is_empty() {
            ui.label(RichText::new("OPEN PROJECTS").small().color(p.faint));
        }
        let mut pick = None;
        for (i, t) in self.tabs.iter().enumerate() {
            let label = if i < 9 {
                format!("{}   ({})", t.name, theme::shortcut(&(i + 1).to_string()))
            } else {
                t.name.clone()
            };
            if ui
                .selectable_label(i == self.active && !self.show_home, label)
                .on_hover_text(t.path.display().to_string())
                .clicked()
            {
                pick = Some(i);
                ui.close();
            }
        }
        if let Some(i) = pick {
            self.select_tab(i);
        }
        let recent: Vec<tabs::Project> = tabs::sorted_projects(&self.projects)
            .into_iter()
            .filter(|pr| {
                !self
                    .tabs
                    .iter()
                    .any(|t| model::same(&t.path, Path::new(&pr.path)))
            })
            .take(8)
            .collect();
        if !recent.is_empty() {
            ui.separator();
            ui.label(RichText::new("RECENT").small().color(p.faint));
            let mut open = None;
            for pr in &recent {
                if ui.button(pr.name()).on_hover_text(&pr.path).clicked() {
                    open = Some(pr.path.clone());
                    ui.close();
                }
            }
            if let Some(o) = open {
                self.open_repo(Path::new(&o));
            }
        }
        ui.separator();
        if ui
            .button(format!("Open folder…   ({})", theme::shortcut("O")))
            .clicked()
        {
            ui.close();
            self.pick_folder();
        }
        if ui.button("Clone…").clicked() {
            ui.close();
            self.dialog = Some(Dialog::Clone {
                url: String::new(),
                parent: self.clone_parent.clone(),
                name: String::new(),
            });
        }
        if ui
            .button(format!("All projects…   ({})", theme::shortcut("T")))
            .clicked()
        {
            ui.close();
            self.open_launcher();
            self.launcher.mode = LauncherMode::Local;
        }
        ui.separator();
        if ui
            .button("New project group…")
            .on_hover_text("Sort the sidebar's projects into groups — Foxa, Personal, Clients …")
            .clicked()
        {
            ui.close();
            self.navui.group_edit = Some(GroupEdit {
                group: None,
                name: String::new(),
                project: None,
                focus: true,
            });
        }
    }

    // ------------------------------------------------------------------ level 1: the rail

    // ------------------------------------------------------------------ level 2: the menu

    /// The branch chip's popup: local branches with a filter (click = checkout), New branch….
    pub(super) fn branch_popup(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        let p = theme::pal(ui);
        ui.set_min_width(260.0);
        ui.set_max_width(300.0);
        let id = egui::Id::unique("nav_branch_filter");
        let r = ui.add(
            egui::TextEdit::singleline(&mut self.navui.branch_filter)
                .id(id)
                .hint_text("⌕  Filter branches")
                .desired_width(280.0),
        );
        if !r.has_focus() && ui.input(|i| i.pointer.any_pressed()).eq(&false) {
            r.request_focus();
        }
        let q = self.navui.branch_filter.to_lowercase();
        let t = &self.tabs[i];
        let mut pick = None;
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .max_width(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for b in t
                    .refs
                    .locals
                    .iter()
                    .filter(|b| q.is_empty() || b.name.to_lowercase().contains(&q))
                {
                    let mut label = if b.is_head {
                        format!("● {}", b.name)
                    } else {
                        format!("   {}", b.name)
                    };
                    if b.ahead > 0 {
                        label.push_str(&format!("  ↑{}", b.ahead));
                    }
                    if b.behind > 0 {
                        label.push_str(&format!("  ↓{}", b.behind));
                    }
                    let r = ui.selectable_label(b.is_head, label);
                    if r.clicked() && !b.is_head {
                        pick = Some(b.name.clone());
                    }
                }
                if t.refs.locals.is_empty() {
                    ui.label(RichText::new("No branches yet").color(p.faint));
                }
            });
        if let Some(b) = pick {
            actions.push(Action::Run(Op::Checkout(b)));
            self.navui.branch_filter.clear();
            ui.close();
        }
        ui.separator();
        if ui
            .button(format!("{}  New branch…", theme::BRANCH))
            .clicked()
        {
            actions.push(Action::Dialog(Dialog::NewBranch {
                name: String::new(),
                start: None,
                start_label: "current HEAD".into(),
                checkout: true,
            }));
            self.navui.branch_filter.clear();
            ui.close();
        }
    }

    /// The project menu's footer: how the branch stands against its upstream, and when it was
    /// last fetched.
    pub(super) fn sync_status(&self, i: usize) -> (egui::Color32, String, String) {
        let p = theme::palette(self.dark);
        let t = &self.tabs[i];
        let now = chrono::Local::now().timestamp();
        let fetched = match t.last_fetch {
            Some(at) => format!(
                "fetched {}",
                model::ago(now - at.elapsed().as_secs() as i64, now)
            ),
            None => "not fetched since FoxLayers started".into(),
        };
        let commits = |n: usize| {
            if n == 1 {
                "1 commit".to_string()
            } else {
                format!("{n} commits")
            }
        };
        match t.head_branch() {
            None => (p.faint, "No branch checked out".into(), String::new()),
            Some(b) => match &b.upstream {
                None => (
                    p.faint,
                    format!("{} isn't on a remote yet", b.name),
                    "Push it to share it".into(),
                ),
                Some(up) => match (b.ahead, b.behind) {
                    (0, 0) => (p.green, format!("Up to date with {up}"), fetched),
                    (a, 0) => (p.accent, format!("{} to push to {up}", commits(a)), fetched),
                    (0, n) => (
                        p.yellow,
                        format!("{} to pull from {up}", commits(n)),
                        fetched,
                    ),
                    (a, n) => (
                        p.yellow,
                        format!("{a} to push · {n} to pull · {up}"),
                        fetched,
                    ),
                },
            },
        }
    }

    // ------------------------------------------------------------------ level 3 pages

    /// The Git tab's row of places: Changes · History, then GitHub's lists (pull requests,
    /// issues, Actions, the branch's CI, releases).
    pub(super) fn git_nav(&mut self, ui: &mut egui::Ui, shown: Item) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let i = self.active;
        let t = &self.tabs[i];
        let changes = t.status.staged.len() + t.status.unstaged.len();
        let n = changes.to_string();
        let ci = self.head_ci(i);
        let mut go = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut tab = |ui: &mut egui::Ui,
                           item: Item,
                           icon: &str,
                           label: &str,
                           right: Right<'_>,
                           tip: &str| {
                if nav::sub_tab(ui, icon, label, right, shown == item)
                    .on_hover_text(tip)
                    .clicked()
                {
                    go = Some(item);
                }
            };
            tab(
                ui,
                Item::Changes,
                "changes",
                "Changes",
                if changes > 0 {
                    Right::Badge(&n)
                } else {
                    Right::None
                },
                "Stage and commit what changed in the project's folder",
            );
            tab(
                ui,
                Item::History,
                "history",
                "History",
                Right::None,
                "Commits and the branch graph",
            );
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(1.0, 18.0), egui::Sense::hover());
            ui.painter()
                .vline(r.center().x, r.y_range(), egui::Stroke::new(1.0, p.border));
            ui.add_space(6.0);
            tab(
                ui,
                Item::Pulls,
                "pr",
                "Pull requests",
                Right::None,
                "GitHub pull requests",
            );
            tab(
                ui,
                Item::Issues,
                "gh",
                "Issues",
                Right::None,
                "GitHub issues",
            );
            tab(
                ui,
                Item::Actions,
                "play",
                "Actions",
                Right::None,
                "GitHub Actions — workflow runs",
            );
            let (dot, color) = match ci {
                Some(Ci::Passed) => ("●", p.green),
                Some(Ci::Failed) => ("●", p.red),
                Some(Ci::Running) => ("●", p.yellow),
                None => ("", p.faint),
            };
            tab(
                ui,
                Item::Ci,
                "ccheck",
                "CI",
                if dot.is_empty() {
                    Right::None
                } else {
                    Right::Color(dot, color)
                },
                "Workflow runs of the current branch",
            );
            tab(
                ui,
                Item::Releases,
                "tag",
                "Releases",
                Right::None,
                "GitHub releases",
            );
            // the branches / stashes / tags column: hidden until asked for (the status bar's
            // branch switches branches)
            if matches!(shown, Item::Changes | Item::History) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let open = git_side_open(&ctx);
                    if nav::sub_tab(ui, "sidebar", "Branches", Right::None, open)
                        .on_hover_text(if open {
                            "Hide the branches, stashes, tags and remotes"
                        } else {
                            "Show the branches, stashes, tags and remotes on the left"
                        })
                        .clicked()
                    {
                        set_git_side_open(&ctx, !open);
                    }
                });
            }
        });
        if let Some(item) = go {
            self.go(Place::Project(i, item), &ctx);
        }
    }

    /// The Git tab's left column (Changes / History): the git sidebar — branches, stashes,
    /// tags, remotes, worktrees, submodules, LFS.
    pub(super) fn git_side(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let i = self.active;
        let ctx = ui.ctx().clone();
        let mut go = None;
        egui::ScrollArea::vertical()
            .id_salt("git_side_scroll")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(8.0);
                let before = self.tabs[i].view;
                crate::views::git_sections(ui, &mut self.tabs[i], actions);
                if self.tabs[i].view != before {
                    // a branch / tag / stash click shows it in History
                    go = Some(Item::History);
                }
                let t = &self.tabs[i];
                if t.tools.snap.shallow || t.tools.snap.sparse.enabled {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(nav::LABEL_X);
                        crate::repotools::status_pills(ui, t);
                    });
                }
                ui.add_space(12.0);
            });
        if let Some(item) = go {
            self.go(Place::Project(i, item), &ctx);
        }
    }

    /// Above Changes / History: the page's name, then Commit / Fetch / Branch / Stash / Git Flow,
    /// ☰ Repository, Refresh and the Git console (icons only when narrow).
    /// The header of Changes / History: where you are, what's pending, the git actions.
    pub(super) fn sc_toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        use crate::look::{self, Kind};
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let staged = tab.status.staged.len();
        let unstaged = tab.status.unstaged.len();
        let changes = staged + unstaged;
        let view = tab.view;
        let (ahead, behind) = tab.head_branch().map_or((0, 0), |b| (b.ahead, b.behind));
        let branch = if tab.refs.head_detached {
            "detached HEAD".to_string()
        } else {
            tab.refs.head_name.clone().unwrap_or_default()
        };
        let overline = format!("Git · {} · {branch}", tab.name);
        let files = |n: usize| {
            if n == 1 {
                "1 file".to_string()
            } else {
                format!("{n} files")
            }
        };
        let mut lead: Vec<String> = Vec::new();
        if view == View::History {
            lead.push(format!("Commits on {branch} and the branches you show"));
            if changes > 0 {
                lead.push(format!("{} changed", files(changes)));
            }
        } else if changes == 0 {
            lead.push("Nothing to commit — the working tree is clean".into());
        } else {
            lead.push(format!("{} changed", files(changes)));
            lead.push(if staged == 0 {
                "nothing staged".into()
            } else {
                format!("{staged} staged")
            });
        }
        if ahead > 0 {
            lead.push(if ahead == 1 {
                "1 commit to push".into()
            } else {
                format!("{ahead} commits to push")
            });
        }
        if behind > 0 {
            lead.push(format!("{behind} to pull"));
        }
        let title = if view == View::History {
            "History"
        } else {
            "Changes"
        };
        let wide = ui.available_width() > 980.0;
        let mut push = Some(push_dialog_for(tab));
        // a pull / push / sync / fetch of this project running or waiting: its button says so
        let job = |pre: &[&str]| {
            tab.jobs
                .iter()
                .find(|t| pre.iter().any(|p| t.starts_with(p)))
                .cloned()
        };
        let sync_job = job(&["Sync", "Pull", "Push"]);
        let fetch_job = job(&["Fetch"]);
        ui.add_space(14.0);
        look::page_header(ui, &overline, title, &lead.join(" · "), |ui| {
            // right to left: the main action first. Both sides moved on: Sync (pull, then push)
            // — a push alone would be turned down. Else what there is to pull / push.
            if let Some(j) = &sync_job {
                look::button(
                    ui,
                    "spin",
                    &crate::shell::doing_text(j),
                    Kind::Primary,
                    false,
                    false,
                )
                .on_hover_text(j);
            }
            if sync_job.is_none()
                && behind > 0
                && ahead > 0
                && look::button(
                    ui,
                    "refresh",
                    &format!("Sync ↓{behind} ↑{ahead}"),
                    Kind::Primary,
                    false,
                    true,
                )
                .on_hover_text(
                    "Pull the new commits in (merge), then push yours — one click. A conflict stops it before the push.",
                )
                .clicked()
            {
                actions.push(Action::Run(Op::Sync {
                    pull: true,
                    push: true,
                }));
            }
            if sync_job.is_none()
                && behind > 0
                && ahead == 0
                && look::button(
                    ui,
                    "down",
                    &format!("Pull {behind}"),
                    Kind::Primary,
                    false,
                    true,
                )
                .on_hover_text("Pull from the tracked branch")
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::Pull { rebase: false }));
            }
            if sync_job.is_none()
                && ahead > 0
                && behind == 0
                && look::button(
                    ui,
                    "up",
                    &format!("Push {ahead}"),
                    Kind::Primary,
                    false,
                    true,
                )
                .on_hover_text("Push your commits")
                .clicked()
            {
                if let Some(d) = push.take() {
                    actions.push(Action::Dialog(d));
                }
            }
            if ahead == 0
                && behind == 0
                && view == View::History
                && changes > 0
                && look::button(
                    ui,
                    "changes",
                    &format!("Commit {changes}"),
                    Kind::Primary,
                    false,
                    true,
                )
                .on_hover_text("Stage and commit your changes")
                .clicked()
            {
                if let Some(t) = self.tabs.get_mut(self.active) {
                    t.view = View::FileStatus;
                }
            }
            if look::button(
                ui,
                "stash",
                if wide { "Stash" } else { "" },
                Kind::Secondary,
                false,
                true,
            )
            .on_hover_text("Stash local changes (all, staged only, or the picked files)")
            .clicked()
            {
                actions.push(Action::Wc(crate::wc::WcAction::StashDialog));
            }
            if look::button(
                ui,
                "branch",
                if wide { "Branch" } else { "" },
                Kind::Secondary,
                false,
                true,
            )
            .on_hover_text("Create a new branch")
            .clicked()
            {
                actions.push(Action::Dialog(Dialog::NewBranch {
                    name: String::new(),
                    start: None,
                    start_label: "current HEAD".into(),
                    checkout: true,
                }));
            }
            if look::button(
                ui,
                if fetch_job.is_some() {
                    "spin"
                } else {
                    "refresh"
                },
                match (wide, fetch_job.is_some()) {
                    (false, _) => "",
                    (true, true) => "Fetching…",
                    (true, false) => "Fetch",
                },
                Kind::Secondary,
                false,
                fetch_job.is_none(),
            )
            .on_hover_text("Fetch from all remotes")
            .clicked()
            {
                actions.push(Action::Run(Op::Fetch));
            }
            self.bw_toolbar(ui, actions);
            ui.add_space(6.0);
            if look::button(ui, "term", "", Kind::Secondary, false, true)
                .on_hover_text("Git console: every command FoxLayers runs, and your own")
                .clicked()
            {
                self.show_log = !self.show_log;
            }
            let repo_btn = look::button(ui, "dots", "", Kind::Secondary, false, true).on_hover_text(
                "Repository menu — refresh, undo, worktrees, Git Flow, LFS, .gitignore, auto-fetch …",
            );
            egui::Popup::menu(&repo_btn).show(|ui| {
                if ui.button("Refresh   F5").clicked() {
                    actions.push(Action::Refresh);
                    ui.close();
                }
                ui.separator();
                self.repo_menu(ui, actions)
            });
        });
        ui.add_space(14.0);
    }

    /// Code → Files: the project's own folder as a tree, with a preview of the picked file.
    pub(super) fn files_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let i = self.active;
        let mut mention = None;
        let mut note = None;
        let mut saved = None;
        let (path, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
        let n = self.shell.files(&path).len();
        egui::Panel::top("files_header")
            .show_separator_line(false)
            .frame(theme::panel(p.base, 28, 4))
            .show(ui, |ui| {
                ui.add_space(14.0);
                let lead = if n == 0 {
                    "The project's files — pick one for a preview".to_string()
                } else {
                    format!("{n} files in git and new ones — pick one to edit it here")
                };
                crate::look::page_header(ui, &format!("Code · {name}"), "Files", &lead, |ui| {
                    if crate::look::button(
                        ui,
                        "code",
                        "Open in editor",
                        crate::look::Kind::Secondary,
                        false,
                        true,
                    )
                    .on_hover_text("Open the project in your code editor")
                    .clicked()
                    {
                        if let Err(e) = crate::desktop::open_in_editor(&path, None, None) {
                            note = Some(e);
                        }
                    }
                });
                ui.add_space(10.0);
            });
        egui::CentralPanel::default()
            .frame(theme::panel(p.base, 20, 4))
            .show(ui, |ui| {
                let t = &mut self.tabs[i];
                let dir = t.path.clone();
                match t.files.ui(ui, &dir, true, false) {
                    Some(crate::agents::overview::FilesAction::Mention(path)) => {
                        mention = Some(path)
                    }
                    Some(crate::agents::overview::FilesAction::Notify(e)) => note = Some(e),
                    Some(crate::agents::overview::FilesAction::Saved(msg)) => saved = Some(msg),
                    // (no Preview tab here: pages open in the browser, served live)
                    Some(crate::agents::overview::FilesAction::Preview(f)) => {
                        match crate::liveserve::url_for(&dir, &f) {
                            Ok(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                            Err(e) => note = Some(e),
                        }
                    }
                    None => {}
                }
            });
        if let Some(e) = note {
            self.notify(e, false);
        }
        if let Some(msg) = saved {
            self.notify(msg, true);
            self.tabs[i].reload_fast();
        }
        // "Mention in prompt" on a project's file: a new chat about it
        if let Some(path) = mention {
            let base = self.base_of(i);
            let (repo, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
            self.agents.open_new(
                &repo,
                &name,
                &base,
                &format!("{} ", crate::prompts::mention(&path)),
            );
        }
    }

    /// A project's Tasks: ClickUp tasks of its Lists, GitHub issues / PRs assigned to you in it,
    /// Linear issues — each with its ticks and One by one / Side by side.
    pub(super) fn project_tasks_ui(&mut self, ui: &mut egui::Ui) {
        use crate::home::tasks::{self, Rows, Source};
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let i = self.active;
        let path = self.tabs[i].path.clone();
        let name = self.tabs[i].name.clone();
        let src = self.navui.tasks.source.unwrap_or(Source::ClickUp);
        #[allow(unused_mut)]
        let mut signed_in = self.github.login().is_some();
        #[cfg(debug_assertions)]
        {
            signed_in |= self.demo_token;
        }
        let rows = match src {
            Source::GitHub => {
                let mut r = self.github_rows(signed_in, p);
                if let Rows::Ready(v) = &mut r {
                    v.retain(|x| x.repo.as_ref().is_some_and(|r| model::same(r, &path)));
                }
                Some(r)
            }
            Source::Linear => Some(self.linear_rows(p)),
            Source::ClickUp => None,
        };
        let repos = self.clickup_repos();
        let agents = crate::clickup::AgentChoice {
            installed: self.agents.installed_kinds(),
            last_kind: self.agents.last_kind,
            last_models: self.agents.last_models.clone(),
        };
        let mut out = Vec::new();
        egui::CentralPanel::default()
            .frame(theme::panel(p.base, 28, 4))
            .show(ui, |ui| {
                ui.add_space(14.0);
                let lead = match src {
                    Source::ClickUp => "Tasks of the ClickUp Lists linked to this project, and of Lists not linked yet — tick them and hand them to an agent",
                    Source::GitHub => "Issues and pull requests of this repository assigned to you — tick them and hand them to an agent",
                    Source::Linear => "Linear issues assigned to you — tick them and hand them to an agent",
                };
                // the source: ClickUp, GitHub issues of this repository, Linear
                const SOURCES: [Source; 3] = [Source::ClickUp, Source::GitHub, Source::Linear];
                let mut idx = SOURCES.iter().position(|s| *s == src).unwrap_or(0);
                crate::look::page_header(ui, &format!("Tasks · {name}"), src.name(), lead, |ui| {
                    if crate::look::seg(
                        ui,
                        egui::Id::unique("project_tasks_source"),
                        &["ClickUp", "GitHub", "Linear"],
                        &mut idx,
                    ) {
                        self.navui.tasks.source = Some(SOURCES[idx]);
                    }
                });
                ui.add_space(14.0);
                match (src, &rows) {
                    (Source::ClickUp, _) => {
                        self.clickup.ui(ui, &repos, &agents);
                    }
                    (s, Some(r)) => {
                        let max = ((ui.available_height() - 60.0) / 32.0).max(4.0) as usize;
                        tasks::rows_panel(ui, &mut self.navui.tasks, s, r, &repos, &mut out, max);
                    }
                    _ => {}
                }
            });
        let cu = self.clickup.take_events();
        self.apply_clickup_events(cu);
        self.apply_home_events(out, &ctx);
    }
}

#[cfg(debug_assertions)]
impl FoxGitApp {
    /// Dev only: `FOXGIT_DEMO=nav[:git|github|code|tasks|home|board|needs]` — the first project with
    /// made-up chats (working · asking · ready), a dev server, pull requests, CI, ClickUp tasks,
    /// and the menu on AI (a chat), Git (Changes), GitHub (Pull requests), Code (Files), Tasks or
    /// Home. Nothing runs, nothing goes over the network.
    pub(super) fn nav_demo(&mut self, arg: &str, ctx: &egui::Context) {
        use crate::agents::overview::Group as G;
        if self.tabs.is_empty() {
            return;
        }
        let i = 0;
        self.select_tab(i);
        let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
        let base = self.base_of(i);
        self.agents.demo_fill(&p, &n, &base, "chat");
        let ids = |app: &Self, repo: &Path| -> Vec<u64> {
            app.agents
                .workspaces()
                .iter()
                .filter(|w| model::same(&w.repo, repo))
                .map(|w| w.id)
                .collect()
        };
        let mine = ids(self, &p);
        let chat = |id: u64, group: G, step, secs, files, why| DemoChat {
            id,
            group,
            step,
            secs,
            files,
            why,
            bg: 0,
        };
        for (k, id) in mine.iter().enumerate() {
            self.navui.demo_chats.push(match k {
                // working, with two things running in the background
                0 => DemoChat {
                    bg: 2,
                    ..chat(*id, G::Working, Some((2, 4)), Some(133), 2, "")
                },
                1 => chat(*id, G::NeedsYou, None, None, 0, "asks to run: pnpm test"),
                2 => chat(*id, G::Ready, None, None, 1, ""),
                _ => chat(*id, G::Done, None, None, 0, ""),
            });
        }
        // the next project: one chat waiting for you (its badge)
        if self.tabs.len() > 1 {
            let (p2, n2) = (self.tabs[1].path.clone(), self.tabs[1].name.clone());
            let base2 = self.base_of(1);
            self.agents.demo_fill(&p2, &n2, &base2, "chat");
            for (k, id) in ids(self, &p2).into_iter().enumerate() {
                self.navui.demo_chats.push(if k == 0 {
                    chat(id, G::NeedsYou, None, None, 0, "answered — your turn")
                } else {
                    chat(id, G::Done, None, None, 0, "")
                });
            }
        }
        // a dev server in the run panel
        self.tabs[i].run.demo = vec![crate::runner::SessionInfo {
            index: usize::MAX,
            title: "dev".into(),
            command: Some("pnpm dev".into()),
            url: Some("http://localhost:3000/".into()),
            alive: true,
        }];
        crate::agents::automations::demo(&mut self.agents, &p, "");
        self.agents.auto.list.truncate(1);
        // GitHub: made-up pull requests, a running workflow, a release, CI of HEAD
        self.demo_token = true;
        self.navui.demo_github = true;
        self.hub.demo_fill(&p);
        self.hub.demo_actions(&p, "running");
        self.hub.demo_releases(&p, "");
        self.hub.show_section(&p, Section::Pulls);
        if let Some(sha) = self.tabs[i].refs.head_oid {
            self.hub.demo_ci(&sha.to_string());
        }
        self.inbox.demo();
        // ClickUp tasks in Lists linked to this project
        let repos = self.clickup_repos();
        self.clickup.demo("", &repos);
        let key = p.display().to_string();
        match arg {
            "git" => {
                // three uncommitted files (throw-away demo repositories only)
                let tmp = p.starts_with(std::env::temp_dir())
                    || p.starts_with("/tmp")
                    || p.starts_with("/private/tmp");
                if tmp && self.tabs[i].status.is_clean() {
                    let _ = std::fs::write(p.join("src/cart.rs"), "pub fn total() {}\n");
                    for f in ["README.md", "src/main.rs"] {
                        if let Ok(mut s) = std::fs::read_to_string(p.join(f)) {
                            s.push_str("// work in progress\n");
                            let _ = std::fs::write(p.join(f), s);
                        }
                    }
                    self.tabs[i].reload_fast();
                }
                let id = egui::Id::unique(("branch_folder", key.as_str(), "local", "feature"));
                ctx.data_mut(|d| d.insert_persisted(id, true));
                self.go(Place::Project(i, Item::Changes), ctx);
            }
            "github" => {
                self.go(Place::Project(i, Item::Pulls), ctx);
            }
            "code" => {
                self.shell.prewarm(&p, ctx);
                self.go(Place::Project(i, Item::Files), ctx);
            }
            "tasks" => {
                self.navui.tasks.source = Some(crate::home::tasks::Source::ClickUp);
                // "Bugs" not linked to a project yet: its tasks show with "Link here"
                self.clickup.cfg.lists.retain(|l| l.list_id != "l2");
                self.go(Place::Project(i, Item::Tasks), ctx);
            }
            "home" => self.go(Place::Home(HomeItem::Overview), ctx),
            "board" => self.go(Place::Home(HomeItem::Board), ctx),
            "new" => self.go(Place::Project(i, Item::NewChat), ctx),
            "needs" => self.go(Place::Home(HomeItem::NeedsYou), ctx),
            "dashboard" => self.go(Place::Home(HomeItem::Dashboard), ctx),
            _ => {
                if let Some(id) = mine.first() {
                    self.go(Place::Project(i, Item::Chat(*id)), ctx);
                }
            }
        }
    }
}

pub(super) fn short_url(u: &str) -> String {
    let s = u
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    match s.split_once(':') {
        Some((host, port)) if host == "localhost" || host == "127.0.0.1" => format!(":{port}"),
        _ => s.to_string(),
    }
}

/// The Git tab's left column (branches, stashes, tags, remotes …) is shown — off by default,
/// kept in egui's saved memory.
pub(super) fn git_side_open(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(egui::Id::unique("git_side_open")))
        .unwrap_or(false)
}

pub(super) fn set_git_side_open(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_persisted(egui::Id::unique("git_side_open"), on));
}

#[cfg(test)]
mod tests {
    use super::short_url;

    #[test]
    fn short_urls_for_the_run_rows() {
        assert_eq!(short_url("http://localhost:3000/"), ":3000");
        assert_eq!(short_url("http://127.0.0.1:5173"), ":5173");
        assert_eq!(short_url("https://example.dev/app"), "example.dev/app");
    }
}
