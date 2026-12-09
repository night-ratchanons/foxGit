//! The window around the pages, from the app's side (`crate::nav` and `crate::shell` draw,
//! this applies): navigation — what's on screen as a [`Place`] (Home or a project + the item of
//! its menu), `go` / `jump` / `go_*`, the last place per project —; the title bar (🦊 app menu,
//! breadcrumb, ⌘K jump bar, usage, update, running job); level 1 (the project rail with
//! notifications, Settings and the account at its bottom); level 2 (a project's menu — header with
//! the branch switcher and Pull / Push, then AI · Git · GitHub · Code · Tasks — or Home's menu,
//! folded to icons in narrow windows); and level 3's own pages: the Changes / History toolbar,
//! Code → Files, a project's Tasks.

use super::{
    push_dialog_for, toolbar_divider, update_button_text, Action, Dialog, FoxGitApp, View,
};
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
    Toggle(Group),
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
        actions: &mut Vec<Action>,
    ) {
        let p = theme::pal(ui);
        let full = ui.max_rect();
        // 🦊 centred over the rail
        let fox_rect = egui::Rect::from_center_size(
            pos2(full.left() + nav::RAIL_W / 2.0, full.center().y),
            vec2(30.0, 28.0),
        );
        let ctx = ui.ctx().clone();
        let logo = self.shell.logo(&ctx);
        let fox = ui
            .scope_builder(egui::UiBuilder::new().max_rect(fox_rect), |ui| match logo {
                Some(id) => ui.add(
                    egui::Button::image(egui::Image::new((id, vec2(18.0, 18.0))))
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .min_size(vec2(30.0, 28.0)),
                ),
                None => theme::ghost_button(ui, "☰", "", 0, false),
            })
            .inner
            .on_hover_text("FoxGit menu — open, clone, projects, theme, updates");
        egui::Popup::menu(&fox).show(|ui| self.repo_menu(ui, actions));
        let mut left_end = full.left() + nav::rail_width(self.nav.rail_wide);
        let mut right_start = full.right();
        let crumb_rect = egui::Rect::from_min_max(
            pos2(
                full.left() + nav::rail_width(self.nav.rail_wide) + 12.0,
                full.top(),
            ),
            pos2(full.center().x - 120.0, full.bottom()),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(crumb_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                self.crumb(ui, ws, place);
                left_end = ui.min_rect().right();
            },
        );
        let right_rect = egui::Rect::from_min_max(
            pos2(full.center().x, full.top()),
            pos2(full.right() - 12.0, full.bottom()),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.usage.chip(ui);
                if let Some((v, page)) = self
                    .update
                    .as_ref()
                    .map(|r| (r.version().to_string(), r.page()))
                {
                    let install = self.updater.install().clone();
                    let (label, hover) = update_button_text(&self.updater.stage, &v, &install);
                    let btn =
                        egui::Button::new(RichText::new(label).small().strong().color(p.on_accent))
                            .fill(p.green)
                            .stroke(Stroke::NONE)
                            .corner_radius(8.0)
                            .min_size(vec2(0.0, 24.0));
                    let resp = ui.add(btn);
                    let resp = if hover.is_empty() {
                        resp
                    } else {
                        resp.on_hover_text(hover)
                    };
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
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(short).small().color(p.subtext))
                        .on_hover_text(r);
                }
                right_start = ui.min_rect().left();
            },
        );
        // the jump bar, centred in the window when there's room
        let room = right_start - left_end - 24.0;
        if room > 120.0 {
            let w = room.min(440.0);
            let x = (full.center().x - w / 2.0)
                .max(left_end + 12.0)
                .min(right_start - 12.0 - w);
            let rect = egui::Rect::from_min_size(pos2(x, full.center().y - 13.5), vec2(w, 27.0));
            let r = ui
                .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    shell::jump_bar(ui, w)
                })
                .inner;
            if r.clicked() {
                self.open_palette(&ctx);
            }
        }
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

    pub(super) fn rail_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws], place: Place) {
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
                    active,
                }
            })
            .collect();
        let d = nav::RailData {
            home_on: matches!(place, Place::Home(_)),
            add_on: place == Place::Projects,
            projects: &projects,
            wide: self.nav.rail_wide,
        };
        let ctx = ui.ctx().clone();
        let mut events = Vec::new();
        let full = ui.max_rect();
        // the projects scroll when there are many; the bottom icons stay
        let bottom_h = 32.0 * 2.0 + 36.0 + 24.0;
        let top = egui::Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - bottom_h));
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
                    "⚙",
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
                    "🔔",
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
            MenuEv::Toggle(g) => {
                if let Some(t) = self.tabs.get(i) {
                    let key = t.path.display().to_string();
                    self.nav.entry(&key).toggle(g);
                }
            }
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
        let hr = nav::header(
            ui,
            &nav::Header {
                initials: &initials,
                color,
                name: &name,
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
        let key = self.tabs[i].path.display().to_string();
        let state = self.nav.get(&key);
        egui::ScrollArea::vertical()
            .id_salt("nav_menu_scroll")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                for g in Group::ALL {
                    // going somewhere opens its group (`NavSaved::visit`); folding it by hand
                    // keeps the place and shows the group's summary
                    let open = state.is_open(g);
                    self.menu_group(ui, ws, i, item, g, open, actions, ev);
                }
                ui.add_space(10.0);
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn menu_group(
        &mut self,
        ui: &mut egui::Ui,
        ws: &[Ws],
        i: usize,
        item: Item,
        g: Group,
        open: bool,
        actions: &mut Vec<Action>,
        ev: &mut Vec<MenuEv>,
    ) {
        let p = theme::pal(ui);
        let path = self.tabs[i].path.clone();
        let mine: Vec<&Ws> = ws.iter().filter(|w| model::same(&w.repo, &path)).collect();
        let live: Vec<&&Ws> = mine.iter().filter(|w| w.group != ChatGroup::Done).collect();
        let summary = match (g, open) {
            (Group::Ai, true) => {
                if live.is_empty() {
                    Vec::new()
                } else {
                    vec![(live.len().to_string(), nm::Tone::Faint)]
                }
            }
            (_, true) => Vec::new(),
            (Group::Ai, false) => nm::ai_summary(
                live.iter()
                    .filter(|w| w.group == ChatGroup::Working)
                    .count(),
                live.iter()
                    .filter(|w| w.group == ChatGroup::NeedsYou)
                    .count(),
                live.len(),
            ),
            (Group::Git, false) => {
                let t = &self.tabs[i];
                let conflicts = t
                    .status
                    .unstaged
                    .iter()
                    .any(|f| f.kind == crate::git::ChangeKind::Conflicted);
                nm::git_summary(t.status.staged.len() + t.status.unstaged.len(), conflicts)
            }
            (Group::GitHub, false) => {
                let info = self.hub_info(i);
                let counts = self.hub.menu_counts(&info, false);
                let ci = self.head_ci(i).map(ci_state);
                nm::github_summary(counts.prs, ci)
            }
            (Group::Code, false) => {
                let s = self.tabs[i].run.sessions();
                nm::code_summary(s.iter().find(|x| x.alive).map(|x| x.title.as_str()))
            }
            (Group::Tasks, false) => {
                let (cu, gh) = self.task_counts(&path);
                nm::tasks_summary(cu, gh, None)
            }
        };
        let r = nav::group_header(ui, g.icon(), g.label(), open, &summary);
        let r = r.on_hover_text(if open { "Fold" } else { "Unfold" });
        if r.clicked() {
            ev.push(MenuEv::Toggle(g));
        }
        if !open {
            return;
        }
        let on = |x: Item| item == x;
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
                let r = nav::item(
                    ui,
                    "▦",
                    "Board",
                    if mine.is_empty() {
                        Right::None
                    } else {
                        Right::Faint(&n)
                    },
                    on(Item::Board),
                    20.0,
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
                let r = nav::item(
                    ui,
                    "⏱",
                    "Automations",
                    if autos == 0 {
                        Right::None
                    } else {
                        Right::Faint(&n)
                    },
                    on(Item::Automations),
                    20.0,
                );
                if r.on_hover_text("Agent runs on a schedule").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Automations)));
                }
            }
            Group::Git => {
                let t = &self.tabs[i];
                let changes = t.status.staged.len() + t.status.unstaged.len();
                let n = changes.to_string();
                let r = nav::item(
                    ui,
                    "±",
                    "Changes",
                    if changes > 0 {
                        Right::Badge(&n)
                    } else {
                        Right::None
                    },
                    on(Item::Changes),
                    0.0,
                );
                if r.on_hover_text("Stage and commit your changes").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Changes)));
                }
                let r = nav::item(ui, "◷", "History", Right::None, on(Item::History), 0.0);
                if r.on_hover_text("Commits and the branch graph").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::History)));
                }
                if item.group() != Group::Git {
                    // another group is in use: Git stays short (branches, the rest in one row)
                    let t = &self.tabs[i];
                    let n = t.refs.locals.len().to_string();
                    let r = nav::item(ui, theme::BRANCH, "Branches", Right::Faint(&n), false, 0.0);
                    if r.on_hover_text("Branches — in History").clicked() {
                        ev.push(MenuEv::Go(Place::Project(i, Item::History)));
                    }
                    let r = nav::item(
                        ui,
                        "▤",
                        "Stashes · Tags · Remotes",
                        Right::Faint("›"),
                        false,
                        0.0,
                    );
                    if r.on_hover_text("Stashes, tags, remotes, worktrees — in History")
                        .clicked()
                    {
                        ev.push(MenuEv::Go(Place::Project(i, Item::History)));
                    }
                    return;
                }
                // the git sidebar: branches, stashes, tags, remotes, worktrees, submodules, LFS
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
                        ui.add_space(34.0);
                        crate::repotools::status_pills(ui, t);
                    });
                }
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
                let r = nav::item(
                    ui,
                    "⇄",
                    "Pull requests",
                    match counts.prs {
                        Some(n) if n > 0 => Right::Badge(&prs),
                        _ => Right::None,
                    },
                    on(Item::Pulls),
                    0.0,
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Pulls)));
                }
                let iss = counts.issues.map(|n| n.to_string()).unwrap_or_default();
                let r = nav::item(
                    ui,
                    "◉",
                    "Issues",
                    match counts.issues {
                        Some(n) if n > 0 => Right::Faint(&iss),
                        _ => Right::None,
                    },
                    on(Item::Issues),
                    0.0,
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Issues)));
                }
                let run = format!("● {} running", counts.running);
                let r = nav::item(
                    ui,
                    "▶",
                    "Actions",
                    if counts.running > 0 {
                        Right::Color(&run, p.yellow)
                    } else {
                        Right::None
                    },
                    on(Item::Actions),
                    0.0,
                );
                if r.on_hover_text("GitHub Actions — workflow runs").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Actions)));
                }
                let rel = counts.release.clone().unwrap_or_default();
                let r = nav::item(
                    ui,
                    "🏷",
                    "Releases",
                    if rel.is_empty() {
                        Right::None
                    } else {
                        Right::Faint(&rel)
                    },
                    on(Item::Releases),
                    0.0,
                );
                if r.clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Releases)));
                }
                let branch = self.tabs[i]
                    .refs
                    .head_name
                    .clone()
                    .unwrap_or_else(|| "HEAD".into());
                let label = format!("CI of {branch}");
                let (txt, col) = match ci {
                    Some(Ci::Passed) => ("passing", p.green),
                    Some(Ci::Failed) => ("failing", p.red),
                    Some(Ci::Running) => ("running", p.yellow),
                    None => ("", p.faint),
                };
                let r = nav::item(
                    ui,
                    "✓",
                    &label,
                    if txt.is_empty() {
                        Right::None
                    } else {
                        Right::Color(txt, col)
                    },
                    on(Item::Ci),
                    0.0,
                );
                if r.on_hover_text("Workflow runs of the current branch")
                    .clicked()
                {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Ci)));
                }
            }
            Group::Code => {
                let r = nav::item(ui, "🗂", "Files", Right::None, on(Item::Files), 0.0);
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
                let r = nav::item(ui, "⌕", "Search", Right::Faint(&key), on(Item::Search), 0.0);
                if r.on_hover_text("Find in files").clicked() {
                    ev.push(MenuEv::Go(Place::Project(i, Item::Search)));
                }
                let open_panel = self.tabs[i].run.open;
                let dir = path.clone();
                let r = nav::item(ui, "▶", "Run", Right::None, false, 0.0);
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
                let r = nav::item(
                    ui,
                    "⌨",
                    "Terminal",
                    if terms > 0 {
                        Right::Faint(&n)
                    } else {
                        Right::None
                    },
                    false,
                    0.0,
                );
                if r.on_hover_text("A new terminal in the run panel").clicked() {
                    ev.push(MenuEv::NewTerminal);
                }
            }
            Group::Tasks => {
                use crate::home::tasks::Source;
                let (cu, gh) = self.task_counts(&path);
                let src = self.navui.tasks.source.unwrap_or(Source::ClickUp);
                for (s, icon, label, n) in [
                    (Source::ClickUp, "☑", "ClickUp", cu),
                    (Source::GitHub, "◎", "GitHub issues", gh),
                    (Source::Linear, "◇", "Linear", None),
                ] {
                    let t = n.map(|n| n.to_string()).unwrap_or_default();
                    let r = nav::item(
                        ui,
                        icon,
                        label,
                        if t.is_empty() || t == "0" {
                            Right::None
                        } else {
                            Right::Faint(&t)
                        },
                        on(Item::Tasks) && src == s,
                        0.0,
                    );
                    if r.on_hover_text("Tick tasks and hand them to an agent")
                        .clicked()
                    {
                        ev.push(MenuEv::TasksSource(s));
                    }
                }
            }
        }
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
        nav::home_header(ui);
        let on = |h: HomeItem| place == Place::Home(h);
        let c = model::counts(ws);
        egui::ScrollArea::vertical()
            .id_salt("nav_home_scroll")
            .auto_shrink(false)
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
                for (h, n) in [
                    (HomeItem::ClickUp, cu),
                    (HomeItem::Linear, lin),
                    (HomeItem::GitHubInbox, gh),
                ] {
                    let t = n
                        .filter(|n| *n > 0)
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    row(
                        ui,
                        h,
                        if t.is_empty() {
                            Right::None
                        } else {
                            Right::Faint(&t)
                        },
                        ev,
                    );
                }
                nav::caps_heading(ui, "More");
                if nav::item(ui, "◔", "AI usage", Right::None, false, 0.0)
                    .on_hover_text("Tokens, cost and plan limits of your agents")
                    .clicked()
                {
                    ev.push(MenuEv::Usage);
                }
                row(ui, HomeItem::Automations, Right::None, ev);
                row(ui, HomeItem::Board, Right::None, ev);
                ui.add_space(10.0);
            });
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
        let r = nav::compact_item(ui, "✦", item.group() == Group::Ai, (needs, true))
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
    pub(super) fn sc_toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let p = theme::pal(ui);
        let changes = tab.status.staged.len() + tab.status.unstaged.len();
        let view = tab.view;
        let wide = ui.available_width() > 900.0;
        let l = |s: &'static str| if wide { s } else { "" };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(6.0);
            ui.label(
                RichText::new(if view == View::History {
                    "History"
                } else {
                    "Changes"
                })
                .size(15.0)
                .strong()
                .color(p.text_strong),
            );
            ui.add_space(12.0);
            if theme::ghost_button(ui, "✚", l("Commit"), changes, false)
                .on_hover_text("Stage and commit changes")
                .clicked()
            {
                if let Some(t) = self.tabs.get_mut(self.active) {
                    t.view = View::FileStatus;
                }
            }
            if theme::ghost_button(ui, "⟳", l("Fetch"), 0, false)
                .on_hover_text("Fetch from all remotes")
                .clicked()
            {
                actions.push(Action::Run(Op::Fetch));
            }
            toolbar_divider(ui);
            if theme::ghost_button(ui, theme::BRANCH, l("Branch"), 0, false)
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
            if theme::ghost_button(ui, "📦", l("Stash"), 0, false)
                .on_hover_text("Stash local changes (all, staged only, or the picked files)")
                .clicked()
            {
                actions.push(Action::Wc(crate::wc::WcAction::StashDialog));
            }
            self.bw_toolbar(ui, actions);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::ghost_button(ui, "📋", l("Log"), 0, self.show_log)
                    .on_hover_text("Git console: every command FoxGit runs, and your own")
                    .clicked()
                {
                    self.show_log = !self.show_log;
                }
                if theme::ghost_button(ui, "↻", l("Refresh"), 0, false)
                    .on_hover_text("Reload (F5)")
                    .clicked()
                {
                    actions.push(Action::Refresh);
                }
                let repo_btn = theme::ghost_button(ui, "☰", l("Repository"), 0, false)
                    .on_hover_text(
                    "Repository menu — undo, worktrees, Git Flow, LFS, .gitignore, auto-fetch …",
                );
                egui::Popup::menu(&repo_btn).show(|ui| self.repo_menu(ui, actions));
            });
        });
    }

    /// Code → Files: the project's own folder as a tree, with a preview of the picked file.
    pub(super) fn files_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let i = self.active;
        let mut mention = None;
        let mut note = None;
        egui::CentralPanel::default()
            .frame(theme::panel(p.base, 14, 10))
            .show(ui, |ui| {
                let t = &mut self.tabs[i];
                let dir = t.path.clone();
                match t.files.ui(ui, &dir, true, false) {
                    Some(crate::agents::overview::FilesAction::Mention(path)) => {
                        mention = Some(path)
                    }
                    Some(crate::agents::overview::FilesAction::Notify(e)) => note = Some(e),
                    None => {}
                }
            });
        if let Some(e) = note {
            self.notify(e, false);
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
            .frame(theme::panel(p.base, 22, 16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tasks").size(20.0).strong().color(p.text_strong));
                    ui.label(RichText::new(format!("· {name}")).size(16.0).color(p.subtext));
                });
                ui.label(
                    RichText::new(match src {
                        Source::ClickUp => "ClickUp tasks of Lists linked to this project, and of Lists not linked to any project yet (Settings → Integrations → ClickUp)",
                        Source::GitHub => "GitHub issues and pull requests of this repository assigned to you",
                        Source::Linear => "Linear issues assigned to you",
                    })
                    .color(p.faint),
                );
                ui.add_space(10.0);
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
        let only = |app: &mut Self, g: Group| app.nav.entry(&key).open = Some(vec![g]);
        match arg {
            "git" => {
                only(self, Group::Git);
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
                only(self, Group::GitHub);
                self.go(Place::Project(i, Item::Pulls), ctx);
            }
            "code" => {
                only(self, Group::Code);
                self.shell.prewarm(&p, ctx);
                self.go(Place::Project(i, Item::Files), ctx);
            }
            "tasks" => {
                only(self, Group::Tasks);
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
        ui.add_space(38.0);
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
