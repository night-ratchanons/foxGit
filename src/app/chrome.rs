//! The window around the pages, from the app's side (`crate::nav` and `crate::shell` draw,
//! this applies): navigation — what's on screen as a [`Place`] (Home or a project + the item of
//! its menu), `go` / `jump` / `go_*`, the last place per project —; the title bar (🦊 app menu,
//! breadcrumb, ⌘K jump bar, usage, update, running job); level 1 (the project rail with
//! notifications, Settings and the account at its bottom); level 2 (a project's menu — header with
//! the branch switcher and Pull / Push, then AI · Git · GitHub · Code · Tasks — or Home's menu,
//! folded to icons in narrow windows); and level 3's own pages: the Changes / History toolbar,
//! Code → Files, a project's Tasks.

use super::{push_dialog_for, update_button_text, Action, Dialog, FoxGitApp, View};
use crate::agents::overview::{Group as ChatGroup, Ws};
use crate::git::Op;
use crate::home::Ci;
use crate::hub::Section;
use crate::nav::model::{self as nm, Group, HomeItem, Item, Jump, Place};
use crate::nav::{self, Right};
use crate::shell::{self, model};
use crate::tabs::{self, LauncherMode};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, RichText, Stroke};
use std::path::{Path, PathBuf};

/// Navigation state that lives for the session (the saved part is `FoxGitApp::nav`).
#[derive(Default)]
pub struct NavUi {
    /// The Home entry shown while Home is selected.
    pub home_item: HomeItem,
    /// The menu opened by hand while the window is narrow.
    pub force_open: bool,
    /// A project's Tasks page: its source tab and ticks.
    pub tasks: crate::home::tasks::TasksState,
    /// The branch switcher's filter.
    branch_filter: String,
    /// Dev only: how demos show chats (working, asking, ready, merged) — nothing really runs.
    #[cfg(debug_assertions)]
    pub demo_chats: Vec<DemoChat>,
    /// Dev only: a made-up GitHub repository for the demo projects.
    #[cfg(debug_assertions)]
    pub demo_github: bool,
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
                if !d.why.is_empty() {
                    w.why = d.why.to_string();
                }
            }
        }
    }
}

/// What a click in the menu asks for (applied after the menu is drawn).
enum MenuEv {
    Go(Place),
    NewChat,
    /// A click on a folded group: go to its last place.
    OpenGroup(Group),
    /// ▾ / ▸ on a group (`bool` = it's the page's group): fold / unfold it in place.
    ToggleGroup(Group, bool),
    ToggleRun,
    RunTask(String, String),
    Focus(usize),
    NewTerminal,
    Url(String),
    TasksSource(crate::home::tasks::Source),
    Usage,
    Expand,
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
                // a group folded by hand opens again when one of its places is shown
                self.nav.reveal(item.group());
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
        }
        if let Some(ctx) = ctx {
            crate::agents::automations::set_page_open(ctx, item == Item::Automations);
        }
        self.nav.visit(&path.display().to_string(), item);
    }

    /// ⌘⇧H / A / G / U / F / I.
    pub(super) fn jump(&mut self, j: Jump, ctx: &egui::Context) {
        if j == Jump::Home || self.tabs.is_empty() {
            return self.go(Place::Home(HomeItem::Overview), ctx);
        }
        let i = self.active;
        let key = self.tabs[i].path.display().to_string();
        match nm::jump_target(j, self.nav.get(&key).last) {
            Some(item) => self.go(Place::Project(i, item), ctx),
            None => self.go(Place::Home(HomeItem::Overview), ctx),
        }
    }

    /// A project just opened: back where it was last time.
    pub(super) fn restore_place(&mut self, i: usize) {
        let Some(t) = self.tabs.get(i) else { return };
        if let Some(item) = self.nav.get(&t.path.display().to_string()).last {
            // the Automations page is a session thing: its board instead
            let item = if item == Item::Automations {
                Item::Board
            } else {
                item
            };
            self.apply_item(i, item, None);
        }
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

    /// New chat: the New chat dialog for a project (the current one by default). The page stays
    /// as it is under the dialog; the chat opens when it starts.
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
        let base = self.base_of(i);
        let (path, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
        self.agents.open_new(&path, &name, &base, "");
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

    pub(super) fn menu_compact(&self, ctx: &egui::Context) -> bool {
        let w = ctx.content_rect().width();
        if self.nav.compact {
            return true;
        }
        nm::compact(w, false) && !self.navui.force_open
    }

    // ------------------------------------------------------------------ title bar

    /// Across the top: 🦊 (the app menu) over the rail, the breadcrumb, the ⌘K jump bar in the
    /// middle, the usage chip (+ update / running job) on the right.
    pub(super) fn title_bar(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        _actions: &mut Vec<Action>,
    ) {
        let p = theme::pal(ui);
        let full = ui.max_rect();
        let ctx = ui.ctx().clone();
        // left: project › group › item
        let mut left_end = full.left();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    pos2(full.left() + 26.0, full.top()),
                    pos2(full.center().x + 80.0, full.bottom()),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                self.crumb(ui, ws, place);
                left_end = ui.min_rect().right();
            },
        );
        // right: the jump bar, then what's going on (agents working, a job, an update, usage)
        let right_rect = egui::Rect::from_min_max(
            pos2(left_end + 16.0, full.top()),
            pos2(full.right() - 18.0, full.bottom()),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                self.usage.chip(ui);
                if let Some((v, page)) = self
                    .update
                    .as_ref()
                    .map(|r| (r.version().to_string(), r.page()))
                {
                    let install = self.updater.install().clone();
                    let (icon, label, hover, progress) =
                        update_button_text(&self.updater.stage, &v, &install);
                    let resp = update_pill(ui, icon, &label, &v, progress).on_hover_text(hover);
                    if resp.clicked() {
                        self.update_clicked(&ctx);
                    }
                    resp.context_menu(|ui| {
                        if ui.button(format!("What's new in {v}")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&page));
                            ui.close();
                        }
                    });
                }
                if let Some(r) = &self.running {
                    let short: String = if r.chars().count() > 30 {
                        format!("{}…", r.chars().take(29).collect::<String>())
                    } else {
                        r.clone()
                    };
                    ui.label(RichText::new(short).small().color(p.subtext))
                        .on_hover_text(r);
                    ui.add(egui::Spinner::new().size(12.0));
                }
                let working = ws.iter().filter(|w| w.group == ChatGroup::Working).count();
                if working > 0
                    && theme::status_chip(ui, &format!("{working} working"), p.green)
                        .on_hover_text("Agent chats working now — open the list")
                        .clicked()
                {
                    self.go(Place::Home(HomeItem::Working), &ctx);
                }
                let w = (ui.available_width() - 4.0).min(380.0);
                if w > 150.0 && shell::jump_bar(ui, w).clicked() {
                    self.open_palette(&ctx);
                }
            },
        );
    }

    /// `project › group › item` — the project opens the switcher, the group its first item.
    fn crumb(&mut self, ui: &mut egui::Ui, ws: &[Ws], place: Place) {
        let p = theme::pal(ui);
        let (name, chat) = match place {
            Place::Project(i, Item::Chat(id)) => (
                self.tabs[i].name.clone(),
                ws.iter().find(|w| w.id == id).map(|w| w.title.clone()),
            ),
            Place::Project(i, Item::Tasks) => (
                self.tabs[i].name.clone(),
                Some(
                    self.navui
                        .tasks
                        .source
                        .unwrap_or(crate::home::tasks::Source::ClickUp)
                        .name()
                        .to_string(),
                ),
            ),
            Place::Project(i, _) => (self.tabs[i].name.clone(), None),
            _ => (String::new(), None),
        };
        let parts = nm::crumb(place, &name, chat.as_deref());
        let font = egui::FontId::proportional(12.5);
        for (k, part) in parts.iter().enumerate() {
            if k > 0 {
                ui.label(RichText::new("›").font(font.clone()).color(p.faint));
            }
            let last = k + 1 == parts.len();
            let text = if k == 0 {
                RichText::new(part)
                    .font(font.clone())
                    .strong()
                    .color(p.text_strong)
            } else if last {
                RichText::new(part).font(font.clone()).color(p.text)
            } else {
                RichText::new(part).font(font.clone()).color(p.subtext)
            };
            let r = ui
                .add(
                    egui::Label::new(text)
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if k == 0 {
                // the project / Home in bold: the same text again, half a point over
                let c = if r.hovered() {
                    p.accent_hover
                } else {
                    p.text_strong
                };
                ui.painter().with_clip_rect(r.rect.expand(1.0)).text(
                    r.rect.left_center() + vec2(0.45, 0.0),
                    egui::Align2::LEFT_CENTER,
                    part,
                    font.clone(),
                    c,
                );
            }
            match (k, place) {
                (0, Place::Project(..)) => {
                    let r = r.on_hover_text("Switch project");
                    egui::Popup::menu(&r).show(|ui| self.projects_menu(ui));
                }
                (1, Place::Project(i, item)) if r.clicked() => {
                    let ctx = ui.ctx().clone();
                    self.go(Place::Project(i, Item::first_of(item.group())), &ctx);
                }
                (0, Place::Home(_)) if r.clicked() => {
                    let ctx = ui.ctx().clone();
                    self.go(Place::Home(HomeItem::Overview), &ctx);
                }
                _ => {}
            }
        }
    }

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
    fn projects_menu(&mut self, ui: &mut egui::Ui) {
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
    }

    // ------------------------------------------------------------------ level 1: the rail

    pub(super) fn rail_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        actions: &mut Vec<Action>,
    ) {
        let colors = self.tab_colors();
        let names: Vec<String> = self.tabs.iter().map(|t| t.name.clone()).collect();
        let marks = nm::distinct_initials(&names);
        let projects: Vec<nav::RailProject> = self
            .tabs
            .iter_mut()
            .zip(colors)
            .enumerate()
            .map(|(i, (t, color))| {
                // the active project's chats are in its menu: the badge is for the others
                let active = matches!(place, Place::Project(a, _) if a == i);
                let needs = if active {
                    0
                } else {
                    ws.iter()
                        .filter(|w| w.group == ChatGroup::NeedsYou && model::same(&w.repo, &t.path))
                        .count()
                };
                let branch = if t.refs.head_detached {
                    "detached HEAD".to_string()
                } else {
                    t.refs.head_name.clone().unwrap_or_default()
                };
                nav::RailProject {
                    key: t.path.display().to_string(),
                    name: t.name.clone(),
                    branch,
                    initials: marks
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| nm::initials(&t.name)),
                    color,
                    needs,
                    running: t.run.sessions().iter().any(|s| s.alive),
                    fresh: self.clickup.alert_count(Some(&t.path)) > 0,
                    // also for the shown project: the rail is where every project's work shows
                    working: nm::rail_work(
                        &ws.iter()
                            .filter(|w| model::same(&w.repo, &t.path))
                            .collect::<Vec<_>>(),
                    ),
                    active,
                }
            })
            .collect();
        let d = nav::RailData {
            home_on: matches!(place, Place::Home(_)),
            home_fresh: self.clickup.alert_count(None) > 0,
            add_on: place == Place::Projects,
            projects: &projects,
            wide: self.nav.rail_wide,
        };
        let ctx = ui.ctx().clone();
        let mut events = Vec::new();
        let full = ui.max_rect();
        // the app's logo at the top: the FoxLayers menu (open, clone, projects, theme, updates)
        const LOGO_H: f32 = 60.0;
        let logo_slot = egui::Rect::from_min_size(
            pos2(full.left() + nav::RAIL_W / 2.0 - 20.0, full.top() + 12.0),
            vec2(40.0, 40.0),
        );
        let logo = self.shell.logo(&ctx);
        let fox = ui
            .scope_builder(egui::UiBuilder::new().max_rect(logo_slot), |ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), egui::Sense::click());
                if let Some(id) = logo {
                    egui::Image::new((id, vec2(40.0, 40.0)))
                        .corner_radius(11.0)
                        .paint_at(ui, rect);
                }
                if resp.hovered() {
                    ui.painter().rect_stroke(
                        rect.expand(2.0),
                        13.0,
                        Stroke::new(2.0, theme::pal(ui).accent),
                        egui::StrokeKind::Inside,
                    );
                }
                resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            })
            .inner
            .on_hover_text("FoxLayers menu — open, clone, projects, theme, updates");
        egui::Popup::menu(&fox).show(|ui| self.repo_menu(ui, actions));
        if self.nav.rail_wide {
            let p = theme::pal(ui);
            let g = ui.painter().layout_job(theme::weighted_job(
                "FoxLayers",
                16.0,
                theme::BOLD,
                p.text_strong,
            ));
            ui.painter().galley(
                pos2(
                    logo_slot.right() + 12.0,
                    logo_slot.center().y - g.size().y / 2.0,
                ),
                g,
                p.text_strong,
            );
        }
        // the projects scroll when there are many; the bottom icons stay
        let bottom_h = 32.0 * 2.0 + 36.0 + 24.0;
        let top = egui::Rect::from_min_max(
            pos2(full.left(), full.top() + LOGO_H),
            pos2(full.right(), full.bottom() - bottom_h),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(top), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("nav_rail_scroll")
                // a press that moves a little must stay a click (and drags reorder projects)
                .scroll_source(
                    egui::scroll_area::ScrollSource::MOUSE_WHEEL
                        | egui::scroll_area::ScrollSource::SCROLL_BAR,
                )
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    events = nav::rail_projects(ui, &d);
                });
        });
        let bottom =
            egui::Rect::from_min_max(pos2(full.left(), full.bottom() - bottom_h), full.max);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bottom)
                .layout(egui::Layout::bottom_up(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add_space(8.0);
                // account
                let login = self.github.login().map(String::from);
                let wide = self.nav.rail_wide;
                let account = login.clone().unwrap_or_else(|| "Connect GitHub".into());
                let r = nav::rail_avatar(
                    ui,
                    login.as_deref(),
                    self.github.has_problem(),
                    wide.then_some(account.as_str()),
                );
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
                        .align(egui::RectAlign::RIGHT_END)
                        .show(|ui| match self.github.account_menu(ui) {
                            Some(crate::account::MenuAction::OpenRemote) => {
                                self.open_launcher();
                                self.launcher.mode = LauncherMode::Remote;
                            }
                            Some(crate::account::MenuAction::SignIn) => self.github.open_signin(),
                            None => {}
                        });
                }
                // settings
                let settings_label = format!("Settings   {}", theme::shortcut(","));
                if nav::rail_icon(
                    ui,
                    "settings",
                    "sliders",
                    wide.then_some(settings_label.as_str()),
                    0,
                    self.settings.open,
                )
                .on_hover_text(format!("Settings   {}", theme::shortcut(",")))
                .clicked()
                {
                    self.settings.open = !self.settings.open;
                }
                // notifications
                let reviews = self.inbox.review_count();
                let popup_id = egui::Id::unique("bell_popup");
                let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
                let bell = nav::rail_icon(
                    ui,
                    "bell",
                    "bell",
                    wide.then_some("Notifications"),
                    reviews + self.shell.unread,
                    open,
                )
                .on_hover_text(if reviews > 0 {
                    format!("{reviews} pull request(s) wait for your review · notifications")
                } else {
                    "Notifications".to_string()
                });
                let mut inbox = false;
                egui::Popup::menu(&bell)
                    .id(popup_id)
                    .align(egui::RectAlign::RIGHT_END)
                    .show(|ui| {
                        inbox = shell::bell_popup(ui, &mut self.shell, reviews);
                    });
                if inbox {
                    self.go_tasks(Some(0), &ctx);
                }
            },
        );
        for e in events {
            match e {
                nav::RailEvent::Home => {
                    let h = self.navui.home_item;
                    self.go(Place::Home(h), &ctx);
                }
                nav::RailEvent::Select(i) => self.select_tab(i),
                nav::RailEvent::ToggleWide => self.nav.rail_wide = !self.nav.rail_wide,
                nav::RailEvent::Move { from, to } => {
                    if from < self.tabs.len() && to < self.tabs.len() {
                        let keep = self.active_id();
                        let t = self.tabs.remove(from);
                        self.tabs.insert(to, t);
                        self.set_active_id(keep);
                    }
                }
                nav::RailEvent::Add => {
                    if place == Place::Projects && !self.tabs.is_empty() {
                        self.show_launcher = false;
                    } else {
                        self.go(Place::Projects, &ctx);
                    }
                }
                nav::RailEvent::Menu(i, m) => {
                    let Some(path) = self.tabs.get(i).map(|t| t.path.clone()) else {
                        continue;
                    };
                    match m {
                        nav::RailMenu::Close => self.close_tab(i),
                        nav::RailMenu::Reveal => tabs::reveal_in_file_manager(&path),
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
            }
        }
    }

    // ------------------------------------------------------------------ level 2: the menu

    pub(super) fn menu_ui(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        actions: &mut Vec<Action>,
    ) {
        let compact = self.menu_compact(ui.ctx());
        let mut ev = Vec::new();
        match place {
            Place::Project(i, item) if compact => {
                self.compact_project_menu(ui, ws, i, item, &mut ev)
            }
            Place::Project(i, item) => self.project_menu(ui, ws, i, item, actions, &mut ev),
            _ if compact => self.compact_home_menu(ui, ws, place, &mut ev),
            _ => self.home_menu(ui, ws, place, &mut ev),
        }
        let ctx = ui.ctx().clone();
        for e in ev {
            self.apply_menu_event(e, &ctx);
        }
    }

    fn apply_menu_event(&mut self, e: MenuEv, ctx: &egui::Context) {
        let i = self.active;
        match e {
            MenuEv::Go(p) => self.go(p, ctx),
            MenuEv::NewChat => self.new_workspace(None),
            MenuEv::OpenGroup(g) => {
                if let Some(t) = self.tabs.get(i) {
                    // back to the group's last place (a chat that's gone → the board)
                    let key = t.path.display().to_string();
                    let item = match self.nav.get(&key).place_in(g) {
                        Item::Chat(id) if !self.agents.has(id) => Item::first_of(g),
                        x => x,
                    };
                    self.go(Place::Project(i, item), ctx);
                }
            }
            MenuEv::ToggleGroup(g, current) => self.nav.toggle_group(g, current),
            MenuEv::ToggleRun => {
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
            MenuEv::RunTask(title, cmd) => {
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
            MenuEv::Focus(k) => {
                if let Some(t) = self.tabs.get_mut(i) {
                    t.run.focus(k);
                }
            }
            MenuEv::NewTerminal => {
                let mut err = None;
                if let Some(t) = self.tabs.get_mut(i) {
                    let dir = t.path.clone();
                    err = t.run.start(&dir, ctx, "Terminal", None).err();
                }
                if let Some(e) = err {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            MenuEv::Url(u) => ctx.open_url(egui::OpenUrl::new_tab(u)),
            MenuEv::TasksSource(s) => {
                self.navui.tasks.source = Some(s);
                self.go(Place::Project(i, Item::Tasks), ctx);
            }
            MenuEv::Usage => self.usage.open = true,
            MenuEv::Expand => {
                self.nav.compact = false;
                self.navui.force_open = true;
            }
        }
    }

    /// A project's menu: header, then AI · Git · GitHub · Code · Tasks.
    fn project_menu(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        i: usize,
        item: Item,
        actions: &mut Vec<Action>,
        ev: &mut Vec<MenuEv>,
    ) {
        let p = theme::pal(ui);
        let color = self.tab_colors().get(i).copied().unwrap_or(p.accent);
        let t = &self.tabs[i];
        let (ahead, behind) = t.head_branch().map_or((0, 0), |b| (b.ahead, b.behind));
        let branch = if t.refs.head_detached {
            t.refs
                .head_oid
                .map(|o| o.to_string()[..7].to_string())
                .unwrap_or_default()
        } else {
            t.refs.head_name.clone().unwrap_or_default()
        };
        let name = t.name.clone();
        let initials = nm::initials(&name);
        let sub = tilde(&t.path);
        let hr = nav::header(
            ui,
            &nav::Header {
                initials: &initials,
                color,
                name: &name,
                sub: &sub,
                branch: &branch,
                ahead,
                behind,
                loading: t.is_loading(),
            },
        );
        let hr_name = hr.name.on_hover_text(t.path.display().to_string());
        egui::Popup::menu(&hr_name).show(|ui| self.project_popup(ui, i, actions));
        let br = hr.branch.on_hover_text("Switch branch");
        egui::Popup::menu(&br)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.branch_popup(ui, i, actions));
        if hr
            .pull
            .on_hover_text("Pull from the tracked branch")
            .clicked()
        {
            actions.push(Action::Dialog(Dialog::Pull { rebase: false }));
        }
        if hr.push.on_hover_text("Push local commits").clicked() {
            actions.push(Action::Dialog(push_dialog_for(&self.tabs[i])));
        }
        if let Some(e) = &self.tabs[i].load_error {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.add(egui::Label::new(RichText::new(e).small().color(p.red)).truncate());
            });
        }
        let (dot, status, fetched) = self.sync_status(i);
        egui::ScrollArea::vertical()
            .id_salt("nav_menu_scroll")
            .auto_shrink(false)
            .max_height((ui.available_height() - 54.0).max(80.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                nav::caps_heading(ui, "Project");
                // one group open at a time — the page's; the others are a line with a summary
                for g in Group::ALL {
                    self.menu_group(ui, ws, i, item, g, actions, ev);
                }
                ui.add_space(10.0);
            });
        nav::menu_footer(ui, dot, &status, &fetched);
    }

    /// A group of the project menu: its header, and when it's the page's group its items under
    /// it (text, on a guide line).
    #[allow(clippy::too_many_arguments)]
    fn menu_group(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        i: usize,
        item: Item,
        g: Group,
        actions: &mut Vec<Action>,
        ev: &mut Vec<MenuEv>,
    ) {
        let p = theme::pal(ui);
        let current = item.group() == g;
        let open = self.nav.group_open(g, current);
        let path = self.tabs[i].path.clone();
        let mine: Vec<&Ws> = ws.iter().filter(|w| model::same(&w.repo, &path)).collect();
        let live: Vec<&&Ws> = mine.iter().filter(|w| w.group != ChatGroup::Done).collect();
        let summary = match g {
            _ if open => Vec::new(),
            Group::Ai => nm::ai_summary(
                live.iter()
                    .filter(|w| w.group == ChatGroup::Working)
                    .count(),
                live.iter()
                    .filter(|w| w.group == ChatGroup::NeedsYou)
                    .count(),
                live.len(),
            ),
            Group::Git => {
                let t = &self.tabs[i];
                let conflicts = t
                    .status
                    .unstaged
                    .iter()
                    .any(|f| f.kind == crate::git::ChangeKind::Conflicted);
                nm::git_summary(t.status.staged.len() + t.status.unstaged.len(), conflicts)
            }
            Group::GitHub => {
                let info = self.hub_info(i);
                let counts = self.hub.menu_counts(&info, false);
                let ci = self.head_ci(i).map(ci_state);
                nm::github_summary(counts.prs, ci)
            }
            Group::Code => {
                let s = self.tabs[i].run.sessions();
                nm::code_summary(s.iter().find(|x| x.alive).map(|x| x.title.as_str()))
            }
            Group::Tasks => {
                let (cu, gh) = self.task_counts(&path);
                nm::tasks_summary(cu, gh, None, self.clickup.alert_count(Some(&path)))
            }
        };
        if g != Group::ALL[0] {
            ui.add_space(if open { 6.0 } else { 2.0 });
        }
        // an open group is a card: where it starts and ends is plain to see
        let card = open.then(|| nav::card_start(ui));
        let r = nav::group_header(ui, g.icon(), g.label(), current, open, &summary);
        let tip = match g {
            Group::Ai => "Agent chats of this project",
            Group::Git => "Changes, history, branches",
            Group::GitHub => "Pull requests, issues, Actions, releases",
            Group::Code => "Files, search, run scripts, terminals",
            Group::Tasks => "ClickUp / GitHub / Linear tasks to hand to an agent",
        };
        let fold_tip = if open {
            "Fold"
        } else {
            "Unfold here — without leaving this page"
        };
        if r.caret.on_hover_text(fold_tip).clicked() {
            ev.push(MenuEv::ToggleGroup(g, current));
        } else if current {
            if r.row.on_hover_text(fold_tip).clicked() {
                ev.push(MenuEv::ToggleGroup(g, current));
            }
        } else if r.row.on_hover_text(tip).clicked() {
            ev.push(MenuEv::OpenGroup(g));
        }
        if !open {
            return;
        }
        let on = |x: Item| item == x;
        let guide = nav::guide_start(ui);
        match g {
            Group::Ai => {
                let key = shell::new_workspace_shortcut();
                if nav::new_chat(ui, &key)
                    .on_hover_text("An agent chat in its own copy of this project (branch + worktree) — type a task, or start it empty")
                    .clicked()
                {
                    ev.push(MenuEv::NewChat);
                }
                for w in &live {
                    let meta = nm::chat_meta(w);
                    let right = nm::chat_right(w);
                    let r = nav::chat_row(
                        ui,
                        &nav::ChatRow {
                            title: &w.title,
                            meta: &meta,
                            right: &right,
                            group: w.group,
                            failed: w.why.starts_with("stopped"),
                        },
                        on(Item::Chat(w.id)),
                    )
                    .on_hover_text(format!(
                        "{}\n{} · from {}\n{}",
                        w.title,
                        w.branch,
                        w.base,
                        model::sub_text(w)
                    ));
                    if r.clicked() {
                        ev.push(MenuEv::Go(Place::Project(i, Item::Chat(w.id))));
                    }
                }
                let n = mine.len().to_string();
                let r = nav::sub_item(
                    ui,
                    "Board",
                    if mine.is_empty() {
                        Right::None
                    } else {
                        Right::Faint(&n)
                    },
                    on(Item::Board),
                );
                if r.on_hover_text("Every chat of this project as a Kanban")
                    .clicked()
                {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Board)));
                }
                let autos = self
                    .agents
                    .auto
                    .list
                    .iter()
                    .filter(|a| model::same(&a.repo, &path))
                    .count();
                let n = autos.to_string();
                let r = nav::sub_item(
                    ui,
                    "Automations",
                    if autos == 0 {
                        Right::None
                    } else {
                        Right::Faint(&n)
                    },
                    on(Item::Automations),
                );
                if r.on_hover_text("Agent runs on a schedule").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Automations)));
                }
                nav::guide_end(ui, guide);
            }
            Group::Git => {
                let t = &self.tabs[i];
                let changes = t.status.staged.len() + t.status.unstaged.len();
                let n = changes.to_string();
                let r = nav::sub_item(
                    ui,
                    "Changes",
                    if changes > 0 {
                        Right::Badge(&n)
                    } else {
                        Right::None
                    },
                    on(Item::Changes),
                );
                if r.on_hover_text("Stage and commit your changes").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Changes)));
                }
                let r = nav::sub_item(ui, "History", Right::None, on(Item::History));
                if r.on_hover_text("Commits and the branch graph").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::History)));
                }
                // the git sidebar: branches, stashes, tags, remotes, worktrees, submodules, LFS
                // — parts of the group, on its guide line
                ui.add_space(4.0);
                let before = self.tabs[i].view;
                crate::views::git_sections(ui, &mut self.tabs[i], actions);
                if self.tabs[i].view != before {
                    // a branch / tag / stash click shows it in History
                    ev.push(MenuEv::Go(Place::Project(i, Item::History)));
                }
                let t = &self.tabs[i];
                if t.tools.snap.shallow || t.tools.snap.sparse.enabled {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(nav::LABEL_X);
                        crate::repotools::status_pills(ui, t);
                    });
                }
                nav::guide_end(ui, guide);
            }
            Group::GitHub => {
                let info = self.hub_info(i);
                let counts = self.hub.menu_counts(&info, true);
                let ci = self.head_ci(i);
                if info.slug.is_none() {
                    let r = nav::fold_row(ui, 0, None, "No GitHub remote — add one…", "", p.faint);
                    if r.clicked() {
                        actions.push(Action::AddRemote);
                    }
                }
                let prs = counts.prs.map(|n| n.to_string()).unwrap_or_default();
                let r = nav::sub_item(
                    ui,
                    "Pull requests",
                    match counts.prs {
                        Some(n) if n > 0 => Right::Badge(&prs),
                        _ => Right::None,
                    },
                    on(Item::Pulls),
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Pulls)));
                }
                let iss = counts.issues.map(|n| n.to_string()).unwrap_or_default();
                let r = nav::sub_item(
                    ui,
                    "Issues",
                    match counts.issues {
                        Some(n) if n > 0 => Right::Faint(&iss),
                        _ => Right::None,
                    },
                    on(Item::Issues),
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Issues)));
                }
                let run = format!("● {} running", counts.running);
                let r = nav::sub_item(
                    ui,
                    "Actions",
                    if counts.running > 0 {
                        Right::Color(&run, p.yellow)
                    } else {
                        Right::None
                    },
                    on(Item::Actions),
                );
                if r.on_hover_text("GitHub Actions — workflow runs").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Actions)));
                }
                let rel = counts.release.clone().unwrap_or_default();
                let r = nav::sub_item(
                    ui,
                    "Releases",
                    if rel.is_empty() {
                        Right::None
                    } else {
                        Right::Faint(&rel)
                    },
                    on(Item::Releases),
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Releases)));
                }
                let branch = self.tabs[i]
                    .refs
                    .head_name
                    .clone()
                    .unwrap_or_else(|| "HEAD".into());
                let (txt, col) = match ci {
                    Some(Ci::Passed) => ("● passing", p.green),
                    Some(Ci::Failed) => ("● failing", p.red),
                    Some(Ci::Running) => ("● running", p.yellow),
                    None => ("", p.faint),
                };
                let r = nav::sub_item(
                    ui,
                    "CI",
                    if txt.is_empty() {
                        Right::None
                    } else {
                        Right::Color(txt, col)
                    },
                    on(Item::Ci),
                );
                if r.on_hover_text(format!("Workflow runs of {branch}"))
                    .clicked()
                {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Ci)));
                }
                nav::guide_end(ui, guide);
            }
            Group::Code => {
                let r = nav::sub_item(ui, "Files", Right::None, on(Item::Files));
                if r.on_hover_text("The project's files: tree + preview")
                    .clicked()
                {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Files)));
                }
                if on(Item::Files) {
                    let ctx = ui.ctx().clone();
                    self.shell.prewarm(&path, &ctx);
                    for (dir, files) in nm::top_folders(self.shell.files(&path), 2, 3) {
                        if dir.is_empty() {
                            nav::fold_row(ui, 0, None, &files.join(" · "), "", p.subtext);
                        } else {
                            nav::fold_row(ui, 0, None, &format!("▾ {dir}"), "", p.subtext);
                            nav::fold_row(ui, 1, None, &files.join(" · "), "", p.subtext);
                        }
                    }
                }
                let key = if cfg!(target_os = "macos") {
                    "⇧ ⌘F".to_string()
                } else {
                    theme::shortcut("Shift+F")
                };
                let r = nav::sub_item(ui, "Search", Right::Faint(&key), on(Item::Search));
                if r.on_hover_text("Find in files").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Search)));
                }
                let open_panel = self.tabs[i].run.open;
                let dir = path.clone();
                let r = nav::sub_item(
                    ui,
                    "Run",
                    if open_panel {
                        Right::Faint("shown")
                    } else {
                        Right::None
                    },
                    false,
                );
                let r = r.on_hover_text(if open_panel {
                    "Hide the run panel · right-click for every script"
                } else {
                    "Show the run panel (the project's scripts in terminals) · right-click for every script"
                });
                if r.clicked() {
                    ev.push(MenuEv::ToggleRun);
                }
                r.context_menu(|ui| {
                    if let Some((title, cmd)) = crate::runner::menu(ui, &mut self.tabs[i].run, &dir)
                    {
                        match cmd {
                            Some(c) => ev.push(MenuEv::RunTask(title, c)),
                            None => ev.push(MenuEv::NewTerminal),
                        }
                    }
                });
                let sessions = self.tabs[i].run.sessions();
                for s in sessions.iter().filter(|s| s.alive && s.command.is_some()) {
                    let right = s
                        .url
                        .as_deref()
                        .map(short_url)
                        .map(|u| format!("{u} ↗"))
                        .unwrap_or_default();
                    let r = nav::fold_row(ui, 0, Some(p.green), &s.title, &right, p.text);
                    let url_hit = s.url.is_some()
                        && r.interact_pointer_pos()
                            .is_some_and(|q| q.x > r.rect.right() - 70.0);
                    if r.clicked() {
                        match (&s.url, url_hit) {
                            (Some(u), true) => ev.push(MenuEv::Url(u.clone())),
                            _ => ev.push(MenuEv::Focus(s.index)),
                        }
                    }
                }
                let tasks: Vec<crate::runner::Task> = self.tabs[i]
                    .run
                    .tasks(&dir)
                    .into_iter()
                    .filter(|t| {
                        !sessions
                            .iter()
                            .any(|s| s.alive && s.command.as_deref() == Some(t.command.as_str()))
                    })
                    .take(6)
                    .collect();
                if !tasks.is_empty() {
                    script_chips(ui, &tasks, ev);
                }
                let terms = sessions
                    .iter()
                    .filter(|s| s.alive && s.command.is_none())
                    .count();
                let n = terms.to_string();
                let r = nav::sub_item(
                    ui,
                    "Terminal",
                    if terms > 0 {
                        Right::Faint(&n)
                    } else {
                        Right::Faint("+")
                    },
                    false,
                );
                if r.on_hover_text("A new terminal in the run panel").clicked() {
                    ev.push(MenuEv::NewTerminal);
                }
                nav::guide_end(ui, guide);
            }
            Group::Tasks => {
                use crate::home::tasks::Source;
                let (cu, gh) = self.task_counts(&path);
                let src = self.navui.tasks.source.unwrap_or(Source::ClickUp);
                // only the sources this project can use: ClickUp always (it explains how to
                // connect), GitHub with a GitHub remote, Linear once it's connected
                let github = self.hub_info(i).slug.is_some();
                let linear = self.linear.connected();
                for (s, label, n, shown) in [
                    (Source::ClickUp, "ClickUp", cu, true),
                    (Source::GitHub, "GitHub issues", gh, github),
                    (
                        Source::Linear,
                        "Linear",
                        None,
                        linear || src == Source::Linear,
                    ),
                ] {
                    if !shown {
                        continue;
                    }
                    let t = n.map(|n| n.to_string()).unwrap_or_default();
                    let new = if s == Source::ClickUp {
                        self.clickup.alert_count(Some(&path))
                    } else {
                        0
                    };
                    let fresh = format!("{new} new");
                    let r = nav::sub_item(
                        ui,
                        label,
                        if new > 0 {
                            Right::Pill(&fresh, p.orange)
                        } else if t.is_empty() || t == "0" {
                            Right::None
                        } else {
                            Right::Faint(&t)
                        },
                        on(Item::Tasks) && src == s,
                    );
                    if r.on_hover_text("Tick tasks and hand them to an agent")
                        .clicked()
                    {
                        ev.push(MenuEv::TasksSource(s));
                    }
                }
                nav::guide_end(ui, guide);
            }
        }
        if let Some(card) = card {
            nav::card_end(ui, card);
        }
        ui.add_space(2.0);
    }

    /// (ClickUp tasks in this project's Lists, GitHub issues / PRs assigned to you in it).
    fn task_counts(&mut self, path: &Path) -> (Option<usize>, Option<usize>) {
        let cu = self.clickup.count_for(path);
        if !self.inbox.loaded() {
            return (cu, None);
        }
        let repos: Vec<String> = self
            .inbox
            .items()
            .iter()
            .filter(|it| it.section == crate::inbox::Section::Assigned)
            .map(|it| it.repo.clone())
            .collect();
        let gh = repos
            .iter()
            .filter(|r| {
                self.github
                    .local_path(r, &self.projects)
                    .is_some_and(|l| model::same(Path::new(&l), path))
            })
            .count();
        (cu, Some(gh))
    }

    /// The project name's ▾ menu.
    fn project_popup(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
        ui.set_min_width(230.0);
        let path = self.tabs[i].path.clone();
        let editor = crate::desktop::editor()
            .map(|e| format!("Open in {}", e.0))
            .unwrap_or_else(|| "Open in editor".into());
        if ui.button(editor).clicked() {
            if let Err(e) = crate::desktop::open_in_editor(&path, None, None) {
                self.notify(e, false);
            }
            ui.close();
        }
        if ui.button("Open in Terminal app").clicked() {
            if let Err(e) = crate::desktop::open_terminal_app(&path) {
                self.notify(e, false);
            }
            ui.close();
        }
        if ui.button("Show in file manager").clicked() {
            tabs::reveal_in_file_manager(&path);
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(path.display().to_string());
            ui.close();
        }
        ui.separator();
        if ui
            .button(format!(
                "New chat here   ({})",
                shell::new_workspace_shortcut()
            ))
            .clicked()
        {
            let p = path.clone();
            self.new_workspace(Some(p));
            ui.close();
        }
        ui.menu_button("Repository", |ui| self.repo_menu(ui, actions));
        if ui.button("Refresh   (F5)").clicked() {
            actions.push(Action::Refresh);
            ui.close();
        }
        if ui
            .button(format!("Settings…   ({})", theme::shortcut(",")))
            .clicked()
        {
            self.settings.open = true;
            ui.close();
        }
        if ui.button("Fold the menu to icons").clicked() {
            self.nav.compact = true;
            self.navui.force_open = false;
            ui.close();
        }
        ui.separator();
        if ui
            .button(format!("Close project   ({})", theme::shortcut("W")))
            .clicked()
        {
            self.close_tab(i);
            ui.close();
        }
    }

    /// The branch chip's popup: local branches with a filter (click = checkout), New branch….
    fn branch_popup(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<Action>) {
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

    /// Home's menu: Overview, the chats by state, every project's tasks, usage / automations /
    /// board.
    fn home_menu(&mut self, ui: &mut egui::Ui, ws: &[Ws], place: Place, ev: &mut Vec<MenuEv>) {
        let p = theme::pal(ui);
        let n = self.tabs.len();
        nav::home_header(ui, &format!("every project · {n} open"));
        let on = |h: HomeItem| place == Place::Home(h);
        let c = model::counts(ws);
        let working = ws.iter().filter(|w| w.group == ChatGroup::Working).count();
        egui::ScrollArea::vertical()
            .id_salt("nav_home_scroll")
            .auto_shrink(false)
            .max_height((ui.available_height() - 54.0).max(80.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                let row =
                    |ui: &mut egui::Ui, h: HomeItem, right: Right<'_>, ev: &mut Vec<MenuEv>| {
                        if nav::item(ui, h.icon(), h.label(), right, on(h), 0.0).clicked() {
                            ev.push(MenuEv::Go(Place::Home(h)));
                        }
                    };
                row(ui, HomeItem::Overview, Right::None, ev);
                let needs = c.needs.to_string();
                row(
                    ui,
                    HomeItem::NeedsYou,
                    if c.needs > 0 {
                        Right::Pill(&needs, p.yellow)
                    } else {
                        Right::None
                    },
                    ev,
                );
                let working = c.working.to_string();
                row(
                    ui,
                    HomeItem::Working,
                    if c.working > 0 {
                        Right::Faint(&working)
                    } else {
                        Right::None
                    },
                    ev,
                );
                let ready = c.ready.to_string();
                row(
                    ui,
                    HomeItem::Ready,
                    if c.ready > 0 {
                        Right::Faint(&ready)
                    } else {
                        Right::None
                    },
                    ev,
                );
                nav::caps_heading(ui, "Tasks of every project");
                let gh = self.inbox.loaded().then(|| self.inbox.items().len());
                let cu = self.clickup.count_all();
                let lin = self.linear.home_count();
                let new = self.clickup.alert_count(None);
                for (h, n) in [
                    (HomeItem::ClickUp, cu),
                    (HomeItem::Linear, lin),
                    (HomeItem::GitHubInbox, gh),
                ] {
                    let t = n
                        .filter(|n| *n > 0)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let fresh = format!("{new} new");
                    row(
                        ui,
                        h,
                        if h == HomeItem::ClickUp && new > 0 {
                            Right::Pill(&fresh, p.orange)
                        } else if t.is_empty() {
                            Right::None
                        } else {
                            Right::Faint(&t)
                        },
                        ev,
                    );
                }
                nav::caps_heading(ui, "More");
                if nav::item(ui, "gauge", "AI usage", Right::None, false, 0.0)
                    .on_hover_text("Tokens, cost and plan limits of your agents")
                    .clicked()
                {
                    ev.push(MenuEv::Usage);
                }
                row(ui, HomeItem::Automations, Right::None, ev);
                row(ui, HomeItem::Board, Right::None, ev);
                ui.add_space(10.0);
            });
        let (dot, text) = match working {
            0 => (p.faint, "No agent is working".to_string()),
            1 => (p.green, "1 agent is working".to_string()),
            n => (p.green, format!("{n} agents are working")),
        };
        let waiting = ws.iter().filter(|w| w.group == ChatGroup::NeedsYou).count();
        let sub = match waiting {
            0 => String::new(),
            1 => "1 chat needs you".to_string(),
            n => format!("{n} chats need you"),
        };
        nav::menu_footer(ui, dot, &text, &sub);
    }

    /// The project menu's footer: how the branch stands against its upstream, and when it was
    /// last fetched.
    fn sync_status(&self, i: usize) -> (egui::Color32, String, String) {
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

    /// The project menu folded to icons (narrow windows).
    fn compact_project_menu(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        i: usize,
        item: Item,
        ev: &mut Vec<MenuEv>,
    ) {
        let path = self.tabs[i].path.clone();
        ui.add_space(8.0);
        let mine: Vec<&Ws> = ws
            .iter()
            .filter(|w| model::same(&w.repo, &path) && w.group != ChatGroup::Done)
            .collect();
        let needs = mine
            .iter()
            .filter(|w| w.group == ChatGroup::NeedsYou)
            .count();
        let r = nav::compact_item(ui, "spark", item.group() == Group::Ai, (needs, true))
            .on_hover_text("AI — chats of this project");
        egui::Popup::menu(&r)
            .align(egui::RectAlign::RIGHT_START)
            .show(|ui| {
                ui.set_min_width(260.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if nav::new_chat(ui, &shell::new_workspace_shortcut()).clicked() {
                    ev.push(MenuEv::NewChat);
                    ui.close();
                }
                for w in &mine {
                    let meta = nm::chat_meta(w);
                    let right = nm::chat_right(w);
                    if nav::chat_row(
                        ui,
                        &nav::ChatRow {
                            title: &w.title,
                            meta: &meta,
                            right: &right,
                            group: w.group,
                            failed: w.why.starts_with("stopped"),
                        },
                        item == Item::Chat(w.id),
                    )
                    .clicked()
                    {
                        ev.push(MenuEv::Go(Place::Project(i, Item::Chat(w.id))));
                        ui.close();
                    }
                }
                for x in [Item::Board, Item::Automations] {
                    if nav::item(ui, x.icon(), x.label(), Right::None, item == x, 20.0).clicked() {
                        ev.push(MenuEv::Go(Place::Project(i, x)));
                        ui.close();
                    }
                }
            });
        let changes = {
            let t = &self.tabs[i];
            t.status.staged.len() + t.status.unstaged.len()
        };
        for x in [
            Item::Changes,
            Item::History,
            Item::Pulls,
            Item::Files,
            Item::Search,
            Item::Tasks,
        ] {
            let badge = if x == Item::Changes { changes } else { 0 };
            let r = nav::compact_item(ui, x.icon(), item == x, (badge, false))
                .on_hover_text(format!("{} · {}", x.group().label(), x.label()));
            if r.clicked() {
                ev.push(MenuEv::Go(Place::Project(i, x)));
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if nav::compact_item(ui, "»", false, (0, false))
                .on_hover_text("Unfold the menu")
                .clicked()
            {
                ev.push(MenuEv::Expand);
            }
        });
    }

    fn compact_home_menu(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        place: Place,
        ev: &mut Vec<MenuEv>,
    ) {
        let c = model::counts(ws);
        ui.add_space(8.0);
        for h in [
            HomeItem::Overview,
            HomeItem::NeedsYou,
            HomeItem::Working,
            HomeItem::Ready,
            HomeItem::ClickUp,
            HomeItem::Linear,
            HomeItem::GitHubInbox,
            HomeItem::Automations,
            HomeItem::Board,
        ] {
            let badge = if h == HomeItem::NeedsYou { c.needs } else { 0 };
            if nav::compact_item(ui, h.icon(), place == Place::Home(h), (badge, true))
                .on_hover_text(h.label())
                .clicked()
            {
                ev.push(MenuEv::Go(Place::Home(h)));
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if nav::compact_item(ui, "»", false, (0, false))
                .on_hover_text("Unfold the menu")
                .clicked()
            {
                ev.push(MenuEv::Expand);
            }
        });
    }

    // ------------------------------------------------------------------ level 3 pages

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
        ui.add_space(14.0);
        look::page_header(ui, &overline, title, &lead.join(" · "), |ui| {
            // right to left: the main action first
            if ahead > 0 {
                if look::button(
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
            } else if behind > 0 {
                if look::button(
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
            } else if view == View::History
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
                "refresh",
                if wide { "Fetch" } else { "" },
                Kind::Secondary,
                false,
                true,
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
                crate::look::page_header(ui, &format!("Tasks · {name}"), src.name(), lead, |_| {});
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
        };
        for (k, id) in mine.iter().enumerate() {
            self.navui.demo_chats.push(match k {
                0 => chat(*id, G::Working, Some((2, 4)), Some(133), 2, ""),
                1 => chat(
                    *id,
                    G::NeedsYou,
                    None,
                    None,
                    0,
                    "asks: may it run pnpm test?",
                ),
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
            "branch" | "menu" => {
                self.go(Place::Project(i, Item::Changes), ctx);
                let id = if arg == "branch" {
                    "nav_header_branch"
                } else {
                    "nav_header_name"
                };
                egui::Popup::open_id(ctx, egui::Id::unique(id).with("popup"));
            }
            "needs" => self.go(Place::Home(HomeItem::NeedsYou), ctx),
            _ => {
                if let Some(id) = mine.first() {
                    self.go(Place::Project(i, Item::Chat(*id)), ctx);
                }
            }
        }
    }
}

/// The run panel's scripts that aren't running, as small "○ test" links under Run.
fn script_chips(ui: &mut egui::Ui, tasks: &[crate::runner::Task], ev: &mut Vec<MenuEv>) {
    let p = theme::pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 2.0);
        ui.add_space(nav::LABEL_X - 2.0);
        for t in tasks {
            let r = ui
                .add(
                    egui::Label::new(
                        RichText::new(format!("○ {}", t.label))
                            .size(12.0)
                            .color(p.subtext),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Run: {}", t.command));
            if r.clicked() {
                ev.push(MenuEv::RunTask(t.label.clone(), t.command.clone()));
            }
        }
    });
    ui.add_space(4.0);
}

/// "localhost:3000" → ":3000".
/// A folder for display: the home folder as `~`.
fn tilde(path: &Path) -> String {
    let s = path.display().to_string();
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

fn short_url(u: &str) -> String {
    let s = u
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    match s.split_once(':') {
        Some((host, port)) if host == "localhost" || host == "127.0.0.1" => format!(":{port}"),
        _ => s.to_string(),
    }
}

fn ci_state(c: Ci) -> nm::CiState {
    match c {
        Ci::Passed => nm::CiState::Passing,
        Ci::Failed => nm::CiState::Failing,
        Ci::Running => nm::CiState::Running,
    }
}

/// The title bar's update pill: [icon · label · vX.Y.Z], the version in a chip of its own, a fill
/// growing under it while it downloads.
fn update_pill(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    version: &str,
    progress: Option<f32>,
) -> egui::Response {
    let p = theme::pal(ui);
    let painter = ui.painter().clone();
    let text = painter.layout_job(theme::weighted_job(
        label,
        12.0,
        theme::SEMIBOLD,
        egui::Color32::PLACEHOLDER,
    ));
    let ver = painter.layout_job(theme::weighted_job(
        &format!("v{}", version.trim_start_matches('v')),
        11.0,
        theme::SEMIBOLD,
        egui::Color32::PLACEHOLDER,
    ));
    let chip_w = ver.size().x + 14.0;
    let w = 10.0 + 14.0 + 6.0 + text.size().x + 8.0 + chip_w + 4.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let fill = if resp.hovered() {
        p.accent_hover
    } else {
        p.accent
    };
    painter.rect_filled(rect, 13.0, fill);
    if let Some(f) = progress {
        let done = egui::Rect::from_min_max(
            rect.min,
            pos2(
                rect.left() + rect.width() * f.clamp(0.0, 1.0),
                rect.bottom(),
            ),
        );
        painter
            .with_clip_rect(done)
            .rect_filled(rect, 13.0, theme::alpha(p.on_accent, 0.18));
    }
    let cy = rect.center().y;
    crate::icons::paint(
        &painter,
        icon,
        pos2(rect.left() + 17.0, cy),
        14.0,
        p.on_accent,
    );
    let x = rect.left() + 30.0;
    painter.galley(pos2(x, cy - text.size().y / 2.0), text.clone(), p.on_accent);
    let chip = egui::Rect::from_min_size(
        pos2(rect.right() - 4.0 - chip_w, rect.top() + 4.0),
        vec2(chip_w, 18.0),
    );
    painter.rect_filled(chip, 9.0, theme::alpha(p.on_accent, 0.22));
    painter.galley(
        pos2(
            chip.center().x - ver.size().x / 2.0,
            cy - ver.size().y / 2.0,
        ),
        ver,
        p.on_accent,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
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
