//! The window around the pages (`crate::shell` draws, this applies): navigation between Home,
//! Workspaces, Source control, Search, Tasks and GitHub; the top bar (fox menu, breadcrumb,
//! jump bar, run chip, usage, notifications, settings, account); the activity rail; the
//! WORKSPACES sidebar; the Source control toolbar (Commit, Pull, Push, Fetch, Branch, Stash …);
//! the status bar.

use super::{
    push_dialog_for, toolbar_divider, update_button_text, Action, Dialog, FoxGitApp, View,
};
use crate::agents::overview::Ws;
use crate::git::Op;
use crate::home::Ci;
use crate::shell::{self, model, Place, SideEvent};
use crate::tabs::{self, LauncherMode};
use crate::theme;
use crate::update;
use eframe::egui;
use egui::{pos2, vec2, RichText, Stroke};
use std::path::{Path, PathBuf};

impl FoxGitApp {
    // ------------------------------------------------------------------ navigation

    /// The place the rail highlights.
    pub(super) fn place(&self) -> Option<Place> {
        if self.show_home || self.tabs.is_empty() {
            return Some(Place::Home);
        }
        if self.show_launcher {
            return Some(if self.launcher.mode == LauncherMode::Inbox {
                Place::Tasks
            } else {
                Place::Home
            });
        }
        Some(match self.tabs[self.active].view {
            View::FileStatus | View::History => Place::SourceControl,
            View::Agents => Place::Workspaces,
            View::Search => Place::Search,
            View::GitHub => Place::GitHub,
        })
    }

    /// Go to a place of the rail.
    pub(super) fn go(&mut self, place: Place, ctx: &egui::Context) {
        match place {
            Place::Home => {
                self.show_home = true;
                self.show_launcher = false;
            }
            Place::Tasks => self.go_tasks(None, ctx),
            Place::Settings => self.settings.open = !self.settings.open,
            _ if self.tabs.is_empty() => {}
            _ => {
                self.show_home = false;
                self.show_launcher = false;
                let t = &mut self.tabs[self.active];
                match place {
                    Place::Workspaces => {
                        t.view = View::Agents;
                        // a chat that's gone: the board
                        if t.agent_chat.is_some_and(|id| !self.agents.has(id)) {
                            t.agent_chat = None;
                        }
                    }
                    Place::SourceControl => {
                        if !matches!(t.view, View::FileStatus | View::History) {
                            t.view = if t.status.is_clean() {
                                View::History
                            } else {
                                View::FileStatus
                            };
                        }
                    }
                    Place::Search => {
                        t.view = View::Search;
                        t.find.focus();
                    }
                    Place::GitHub => t.view = View::GitHub,
                    _ => {}
                }
            }
        }
    }

    /// The Tasks page (Projects → Inbox), on a source when given (0 GitHub, 1 Linear, 2 ClickUp).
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

    /// A project's main checkout → its Source control.
    pub(super) fn go_main(&mut self, repo: &Path, ctx: &egui::Context) {
        if self.tab_of(repo).is_some() {
            self.go(Place::SourceControl, ctx);
        }
    }

    /// An agent chat, in its project's tab.
    pub(super) fn go_chat(&mut self, repo: &Path, id: u64, ctx: &egui::Context) {
        if let Some(i) = self.tab_of(repo) {
            let t = &mut self.tabs[i];
            t.view = View::Agents;
            t.agent_chat = Some(id);
            crate::agents::automations::set_page_open(ctx, false);
        }
    }

    /// The board (or the Automations page) of the current project.
    pub(super) fn go_board(&mut self, automations: bool, repo: Option<&Path>, ctx: &egui::Context) {
        let i = match repo {
            Some(r) => self.tab_of(r),
            None if self.tabs.is_empty() => None,
            None => {
                let i = self.active;
                self.select_tab(i);
                Some(i)
            }
        };
        if let Some(i) = i {
            let t = &mut self.tabs[i];
            t.view = View::Agents;
            t.agent_chat = None;
            crate::agents::automations::set_page_open(ctx, automations);
        }
    }

    /// New workspace: the New chat dialog for a project (the current one by default).
    /// The page stays as it is under the dialog; the chat opens when it starts.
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

    // ------------------------------------------------------------------ data for the shell

    /// The open projects for the WORKSPACES tree.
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
        let tab = self.tabs.get(i)?;
        let sha = tab.refs.head_oid?.to_string();
        let refs = &tab.refs;
        let mut names: Vec<&String> = refs.remote_names.iter().collect();
        names.sort_by_key(|n| *n != "origin");
        let url = names
            .into_iter()
            .filter_map(|n| refs.remote_urls.get(n))
            .find(|u| crate::github::repo_slug(u).is_some())?
            .clone();
        let slug = crate::github::repo_slug(&url)?;
        #[allow(unused_mut)]
        let mut token = self.github.token_for(&url);
        #[cfg(debug_assertions)]
        if self.demo_token {
            token.get_or_insert_with(|| "demo".into());
        }
        let token = token?;
        let checks = self.hub.commit_checks(&slug, &token, &sha)??;
        Ci::from_checks(&checks)
    }

    // ------------------------------------------------------------------ rail

    pub(super) fn rail_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws]) {
        let c = model::counts(ws);
        let d = shell::RailData {
            on: self.place(),
            has_repo: !self.tabs.is_empty(),
            changes: self
                .tabs
                .get(self.active)
                .map_or(0, |t| t.status.staged.len() + t.status.unstaged.len()),
            needs: c.needs,
            working: c.working > 0,
            settings_open: self.settings.open,
        };
        if let Some(place) = shell::rail(ui, &d) {
            let ctx = ui.ctx().clone();
            self.go(place, &ctx);
        }
    }

    // ------------------------------------------------------------------ workspace sidebar

    pub(super) fn workspace_sidebar_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws], compact: bool) {
        let nodes = model::tree(&self.shell_projects(), ws);
        let on = self.side_on(ui.ctx());
        let projects = self.projects.clone();
        let pinned = move |p: &Path| {
            let s = p.display().to_string();
            projects
                .iter()
                .any(|x| x.pinned && model::same(Path::new(&x.path), Path::new(&s)))
        };
        let tasks = self.inbox_task_count();
        let d = shell::SideData {
            nodes: &nodes,
            ws,
            compact,
            on,
            tasks,
            reviews: self.inbox.review_count(),
            has_repo: !self.tabs.is_empty(),
            pinned: &pinned,
        };
        let events = shell::workspace_sidebar(ui, &d);
        let ctx = ui.ctx().clone();
        for e in events {
            match e {
                SideEvent::Home => self.go(Place::Home, &ctx),
                SideEvent::Tasks => self.go_tasks(None, &ctx),
                SideEvent::Inbox => self.go_tasks(Some(0), &ctx),
                SideEvent::Board => self.go_board(false, None, &ctx),
                SideEvent::Automations => self.go_board(true, None, &ctx),
                SideEvent::BoardOf(p) => self.go_board(false, Some(&p), &ctx),
                SideEvent::Main(p) => self.go_main(&p, &ctx),
                SideEvent::Chat(p, id) => self.go_chat(&p, id, &ctx),
                SideEvent::New(p) => self.new_workspace(p),
                SideEvent::Close(p) => {
                    if let Some(i) = self.tabs.iter().position(|t| model::same(&t.path, &p)) {
                        self.close_tab(i);
                    }
                }
                SideEvent::Refresh(p) => {
                    if let Some(t) = self.tabs.iter_mut().find(|t| model::same(&t.path, &p)) {
                        t.reload_fast();
                        t.start_history_load(Some(&ctx));
                    }
                }
                SideEvent::Reveal(p) => tabs::reveal_in_file_manager(&p),
                SideEvent::Editor(p) => {
                    if let Err(e) = crate::desktop::open_in_editor(&p, None, None) {
                        self.notify(e, false);
                    }
                }
                SideEvent::Pin(p) => {
                    let key = self
                        .projects
                        .iter()
                        .find(|x| model::same(Path::new(&x.path), &p))
                        .map(|x| x.path.clone())
                        .unwrap_or_else(|| p.display().to_string());
                    self.toggle_pin(&key);
                }
            }
        }
    }

    /// What the WORKSPACES sidebar highlights.
    fn side_on(&self, ctx: &egui::Context) -> shell::SideOn {
        use shell::SideOn;
        if self.show_home || self.tabs.is_empty() {
            return SideOn::Home;
        }
        if self.show_launcher {
            return match self.launcher.mode {
                LauncherMode::Inbox if crate::linear::shown_source(ctx) == 0 => SideOn::Inbox,
                LauncherMode::Inbox => SideOn::Tasks,
                _ => SideOn::Nothing,
            };
        }
        let t = &self.tabs[self.active];
        match t.view {
            View::Agents => match t.agent_chat.filter(|id| self.agents.has(*id)) {
                Some(id) => SideOn::Chat(id),
                None if crate::agents::automations::page_open(ctx) => SideOn::Automations,
                None => SideOn::Board,
            },
            View::FileStatus | View::History => SideOn::Main(t.path.clone()),
            _ => SideOn::Nothing,
        }
    }

    /// Tasks in the rows-based sources, when loaded (the sidebar's Tasks count).
    fn inbox_task_count(&self) -> Option<usize> {
        self.inbox.loaded().then(|| {
            self.inbox
                .items()
                .iter()
                .filter(|i| i.section == crate::inbox::Section::Assigned)
                .count()
        })
    }

    // ------------------------------------------------------------------ top bar

    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui, ws: &[Ws], actions: &mut Vec<Action>) {
        let p = theme::pal(ui);
        let full = ui.max_rect();
        let mut left_end = full.left();
        let mut right_start = full.right();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // the fox: the app menu (open, clone, projects, theme, updates, about …)
            let ctx = ui.ctx().clone();
            let logo = self.shell.logo(&ctx);
            let fox = match logo {
                Some(id) => ui.add(
                    egui::Button::image(egui::Image::new((id, vec2(20.0, 20.0))))
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .min_size(vec2(28.0, 28.0)),
                ),
                None => theme::ghost_button(ui, "☰", "", 0, false),
            }
            .on_hover_text("FoxGit menu — open, clone, projects, theme, updates");
            egui::Popup::menu(&fox).show(|ui| self.repo_menu(ui, actions));
            self.crumb(ui, ws);
            left_end = ui.min_rect().right();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match self.github.toolbar_button(ui) {
                    Some(crate::account::MenuAction::OpenRemote) => {
                        self.open_launcher();
                        self.launcher.mode = LauncherMode::Remote;
                    }
                    Some(crate::account::MenuAction::SignIn) => self.github.open_signin(),
                    None => {}
                }
                if theme::ghost_button(ui, "⚙", "", 0, self.settings.open)
                    .on_hover_text(format!("Settings ({})", theme::shortcut(",")))
                    .clicked()
                {
                    self.settings.open = !self.settings.open;
                }
                let reviews = self.inbox.review_count();
                let popup_id = egui::Id::unique("bell_popup");
                let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
                let bell = shell::bell(ui, reviews + self.shell.unread, open).on_hover_text(
                    if reviews > 0 {
                        format!("{reviews} pull request(s) wait for your review · notifications")
                    } else {
                        "Notifications".to_string()
                    },
                );
                let mut inbox = false;
                egui::Popup::menu(&bell).id(popup_id).show(|ui| {
                    inbox = shell::bell_popup(ui, &mut self.shell, reviews);
                });
                if inbox {
                    let ctx = ui.ctx().clone();
                    self.go_tasks(Some(0), &ctx);
                }
                self.usage.chip(ui);
                self.run_chip(ui);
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
                            .corner_radius(12.0)
                            .min_size(vec2(0.0, 24.0));
                    let resp = ui.add(btn);
                    let resp = if hover.is_empty() {
                        resp
                    } else {
                        resp.on_hover_text(hover)
                    };
                    if resp.clicked() {
                        let ctx = ui.ctx().clone();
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
                    let short: String = if r.chars().count() > 34 {
                        format!("{}…", r.chars().take(33).collect::<String>())
                    } else {
                        r.clone()
                    };
                    ui.add(egui::Spinner::new().size(13.0));
                    ui.label(RichText::new(short).small().color(p.subtext))
                        .on_hover_text(r);
                }
                right_start = ui.min_rect().left();
            });
        });
        // the jump bar, centred in the window when there's room
        let room = right_start - left_end - 24.0;
        if room > 120.0 {
            let w = room.min(440.0);
            let x = (full.center().x - w / 2.0)
                .max(left_end + 12.0)
                .min(right_start - 12.0 - w);
            let rect = egui::Rect::from_min_size(pos2(x, full.center().y - 14.0), vec2(w, 28.0));
            let r = ui
                .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    shell::jump_bar(ui, w)
                })
                .inner;
            if r.clicked() {
                let ctx = ui.ctx().clone();
                self.open_palette(&ctx);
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

    /// `project › ⎇ branch` (or the chat's branch in Workspaces).
    fn crumb(&mut self, ui: &mut egui::Ui, ws: &[Ws]) {
        let p = theme::pal(ui);
        let Some(tab) = self.tabs.get(self.active) else {
            ui.label(RichText::new("FoxGit").strong().color(p.text_strong));
            return;
        };
        if self.show_home || self.show_launcher {
            ui.label(RichText::new("FoxGit").strong().color(p.text_strong));
            return;
        }
        let name = tab.name.clone();
        let chat = (tab.view == View::Agents)
            .then_some(tab.agent_chat)
            .flatten()
            .and_then(|id| ws.iter().find(|w| w.id == id));
        let branch = match chat {
            Some(w) => w.branch.clone(),
            None if tab.refs.head_detached => "detached HEAD".into(),
            None => tab.refs.head_name.clone().unwrap_or_default(),
        };
        let r = ui
            .add(
                egui::Button::new(RichText::new(&name).strong().color(p.text_strong))
                    .fill(egui::Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .min_size(vec2(0.0, 26.0)),
            )
            .on_hover_text(format!("{}\nSwitch project", tab.path.display()));
        egui::Popup::menu(&r).show(|ui| self.projects_menu(ui));
        ui.label(RichText::new("›").color(p.faint));
        if !branch.is_empty() {
            let color = if chat.is_some() {
                p.purple
            } else {
                p.accent_hover
            };
            let r = ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{} {branch}", theme::BRANCH))
                            .small()
                            .color(color),
                    )
                    .fill(theme::alpha(color, 0.10))
                    .stroke(Stroke::new(1.0, theme::alpha(color, 0.35)))
                    .corner_radius(8.0)
                    .min_size(vec2(0.0, 22.0)),
                )
                .on_hover_text(if chat.is_some() {
                    "The agent's own branch and copy of the code (a git worktree)"
                } else {
                    "Your checkout — Source control"
                });
            if r.clicked() && chat.is_none() {
                let ctx = ui.ctx().clone();
                self.go(Place::SourceControl, &ctx);
            }
        }
    }

    /// The breadcrumb's project menu: switch, open, clone, close.
    fn projects_menu(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        ui.set_min_width(240.0);
        ui.label(RichText::new("OPEN PROJECTS").small().color(p.faint));
        let mut pick = None;
        for (i, t) in self.tabs.iter().enumerate() {
            let label = if i < 9 {
                format!("{}   ({})", t.name, theme::shortcut(&(i + 1).to_string()))
            } else {
                t.name.clone()
            };
            if ui
                .selectable_label(i == self.active, label)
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
        if let Some(t) = self.tabs.get(self.active) {
            let name = t.name.clone();
            ui.separator();
            if ui
                .button(format!("Close {name}   ({})", theme::shortcut("W")))
                .clicked()
            {
                ui.close();
                self.close_tab(self.active);
            }
        }
    }

    /// The current project's run panel in a chip: what runs + its localhost URL, or ▶ Run.
    fn run_chip(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let dir = tab.path.clone();
        let mut notes = Vec::new();
        match tab.run.live() {
            Some((title, url)) => {
                if let Some(u) = &url {
                    let short = u
                        .trim_start_matches("http://")
                        .trim_start_matches("https://")
                        .trim_end_matches('/');
                    if shell::chip(
                        ui,
                        RichText::new(format!("{short} ↗")).color(p.green),
                        p.green,
                        true,
                    )
                    .on_hover_text(format!("Open {u} in the browser"))
                    .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                    }
                }
                let r = shell::chip(
                    ui,
                    RichText::new(format!("● {title}")).color(p.green),
                    p.green,
                    true,
                )
                .on_hover_text("Running in the run panel — click to show or hide it");
                if r.clicked() {
                    tab.run.open = !tab.run.open;
                }
            }
            None => {
                let r = shell::chip(
                    ui,
                    RichText::new("▶ Run").color(p.subtext),
                    p.subtext,
                    false,
                )
                .on_hover_text(
                    "Run the project's scripts in a terminal (package.json, Cargo, Makefile, Go)",
                );
                egui::Popup::menu(&r).show(|ui| {
                    if let Some((title, cmd)) = crate::runner::menu(ui, &mut tab.run, &dir) {
                        if let Err(e) = tab.run.start(&dir, &ctx, &title, cmd.as_deref()) {
                            notes.push(format!("Could not start a terminal: {e}"));
                        }
                    }
                });
            }
        }
        for n in notes {
            self.notify(n, false);
        }
    }

    // ------------------------------------------------------------------ Source control toolbar

    /// Changes | History, then the git actions that used to be the app toolbar.
    pub(super) fn sc_toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (ahead, behind) = tab
            .head_branch()
            .map(|b| (b.ahead, b.behind))
            .unwrap_or((0, 0));
        let changes = tab.status.staged.len() + tab.status.unstaged.len();
        let view = tab.view;
        // narrow window: the git buttons show their icon only (the tooltips say what they are)
        let wide = ui.available_width() > 1060.0;
        let l = |s: &'static str| if wide { s } else { "" };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut idx = usize::from(view == View::History);
            let changes_label = if changes > 0 {
                format!("Changes  {changes}")
            } else {
                "Changes".to_string()
            };
            let switched = ui
                .push_id("sc_switch", |ui| {
                    theme::segmented(ui, &[&changes_label, "History"], &mut idx)
                })
                .inner;
            if switched {
                if let Some(t) = self.tabs.get_mut(self.active) {
                    t.view = if idx == 1 {
                        View::History
                    } else {
                        View::FileStatus
                    };
                }
            }
            ui.add_space(6.0);
            toolbar_divider(ui);
            let repo_btn = theme::ghost_button(ui, "☰", l("Repository"), 0, false).on_hover_text(
                "Repository menu — undo, worktrees, Git Flow, LFS, .gitignore, auto-fetch …",
            );
            egui::Popup::menu(&repo_btn).show(|ui| self.repo_menu(ui, actions));
            toolbar_divider(ui);
            if theme::ghost_button(ui, "✚", l("Commit"), changes, false)
                .on_hover_text("Stage and commit changes")
                .clicked()
            {
                if let Some(t) = self.tabs.get_mut(self.active) {
                    t.view = View::FileStatus;
                }
            }
            if theme::ghost_button(ui, "⬇", l("Pull"), behind, false)
                .on_hover_text("Pull from the tracked branch")
                .clicked()
            {
                actions.push(Action::Dialog(Dialog::Pull { rebase: false }));
            }
            if theme::ghost_button(ui, "⬆", l("Push"), ahead, false)
                .on_hover_text("Push local commits")
                .clicked()
            {
                if let Some(t) = self.tabs.get(self.active) {
                    actions.push(Action::Dialog(push_dialog_for(t)));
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
            });
        });
    }

    // ------------------------------------------------------------------ status bar

    pub(super) fn status_bar_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws]) {
        let p = theme::pal(ui);
        let ci = (!self.tabs.is_empty())
            .then(|| self.head_ci(self.active))
            .flatten();
        let ctx = ui.ctx().clone();
        let mut go_ws = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let small = |t: String| RichText::new(t).small();
            if let Some(tab) = self.tabs.get(self.active) {
                let branch = tab
                    .refs
                    .head_name
                    .clone()
                    .unwrap_or_else(|| "(none)".into());
                let detached = if tab.refs.head_detached {
                    " (detached)"
                } else {
                    ""
                };
                let mut b = format!("{} {branch}{detached}", theme::BRANCH);
                let up = tab.head_branch().and_then(|h| h.upstream.clone());
                if let Some(h) = tab.head_branch() {
                    if h.ahead > 0 {
                        b.push_str(&format!(" ↑{}", h.ahead));
                    }
                    if h.behind > 0 {
                        b.push_str(&format!(" ↓{}", h.behind));
                    }
                }
                ui.label(small(b).color(p.text)).on_hover_text(format!(
                    "{}{}",
                    tab.path.display(),
                    up.map(|u| format!("\ntracks {u}")).unwrap_or_default()
                ));
                let files = tab.status.staged.len() + tab.status.unstaged.len();
                ui.label(
                    small(format!(
                        "± {files} file{}",
                        if files == 1 { "" } else { "s" }
                    ))
                    .color(p.subtext),
                )
                .on_hover_text(format!(
                    "{} staged · {} unstaged · {} commits loaded{}",
                    tab.status.staged.len(),
                    tab.status.unstaged.len(),
                    tab.commits.len(),
                    if tab.commits.len() >= tab.commit_limit {
                        "+"
                    } else {
                        ""
                    }
                ));
                if let Some(c) = ci {
                    let (g, col) = c.glyph(p);
                    ui.label(small(format!("CI {g}")).color(col))
                        .on_hover_text("GitHub checks of HEAD");
                }
                if tab.is_loading() {
                    ui.add(egui::Spinner::new().size(11.0));
                }
                if let Some(e) = &tab.load_error {
                    ui.label(small(e.clone()).color(p.red));
                }
            } else {
                ui.label(
                    small(format!("{} saved project(s)", self.projects.len())).color(p.subtext),
                );
            }
            let parts = model::summary(model::counts(ws));
            if !parts.is_empty() {
                let c = model::counts(ws);
                let mut job = egui::text::LayoutJob::default();
                let font = egui::TextStyle::Small.resolve(ui.style());
                job.append(
                    "✨ ",
                    0.0,
                    egui::TextFormat::simple(font.clone(), p.accent_hover),
                );
                for (k, part) in parts.iter().enumerate() {
                    if k > 0 {
                        job.append(" · ", 0.0, egui::TextFormat::simple(font.clone(), p.faint));
                    }
                    let color = if part.ends_with("needs you") && c.needs > 0 {
                        p.yellow
                    } else {
                        p.subtext
                    };
                    job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
                }
                if ui
                    .add(egui::Label::new(job).sense(egui::Sense::click()))
                    .on_hover_text("Agent chats — click for Workspaces")
                    .clicked()
                {
                    go_ws = true;
                }
            }
            if let Some(tab) = self.tabs.get(self.active) {
                crate::repotools::status_pills(ui, tab);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = match &self.update {
                    Some(r) => format!(
                        "FoxGit {} · update {} available",
                        update::VERSION,
                        r.version()
                    ),
                    None if self.last_update_check > 0 && update::enabled() => {
                        format!("FoxGit {} · up to date", update::VERSION)
                    }
                    None => format!("FoxGit {}", update::VERSION),
                };
                let r = ui
                    .add(egui::Label::new(small(text).color(p.faint)).sense(egui::Sense::click()))
                    .on_hover_text(if update::enabled() {
                        "Click to check for updates"
                    } else {
                        "About FoxGit"
                    });
                if r.clicked() {
                    if update::enabled() {
                        self.start_update_check(&ctx, true);
                    } else {
                        self.show_about = true;
                    }
                }
            });
        });
        if go_ws {
            self.go(Place::Workspaces, &ctx);
        }
    }
}
