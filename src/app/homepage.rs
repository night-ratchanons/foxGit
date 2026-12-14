//! Home (`crate::home`) from the app's side: the data it shows (projects, chats, usage,
//! automations, CI, review requests, tasks from GitHub / Linear / ClickUp) and what its clicks
//! do (start a chat, open one, merge, open a project, start ticked tasks …).

use super::{Dialog, FoxGitApp, View};
use crate::agents::overview::{BatchStart, BatchTask, Group, StartReq, Ws};
use crate::agents::Pane;
use crate::home::tasks::{self, Pick, Row, Rows};
use crate::home::{AutoRow, Card, CiRow, HomeData, HomeEvent, Pickable, Review};
use crate::inbox::Section;
use crate::shell::model;
use crate::tabs;
use crate::theme;
use eframe::egui;
use std::path::{Path, PathBuf};

impl FoxGitApp {
    pub(super) fn home_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws]) {
        let ctx = ui.ctx().clone();
        let p = theme::pal(ui);
        // projects for the composer: the open ones (current first), then recent ones
        let colors = self.tab_colors();
        let mut pickable: Vec<Pickable> = self
            .tabs
            .iter()
            .zip(&colors)
            .map(|(t, c)| Pickable {
                path: t.path.clone(),
                name: t.name.clone(),
                open: true,
                color: *c,
            })
            .collect();
        if self.active < pickable.len() {
            let a = pickable.remove(self.active);
            pickable.insert(0, a);
        }
        for pr in tabs::sorted_projects(&self.projects).into_iter().take(12) {
            let path = PathBuf::from(&pr.path);
            if !pickable.iter().any(|x| model::same(&x.path, &path)) {
                pickable.push(Pickable {
                    path,
                    name: pr.name(),
                    open: false,
                    color: tabs::project_color(&pr.path),
                });
            }
        }
        let chosen = self.home.composer.chosen(&pickable).map(|x| x.path.clone());
        let branches =
            chosen.and_then(
                |c| match self.tabs.iter().find(|t| model::same(&t.path, &c)) {
                    Some(t) => Some((
                        t.refs.locals.iter().map(|b| b.name.clone()).collect(),
                        if t.refs.head_detached {
                            String::new()
                        } else {
                            t.refs.head_name.clone().unwrap_or_default()
                        },
                    )),
                    None => self.home.branches_of(&c, &ctx),
                },
            );
        let cards = self.home_cards(ws);
        let ci: Vec<CiRow> = (0..self.tabs.len())
            .filter_map(|i| {
                let c = self.head_ci(i)?;
                let t = &self.tabs[i];
                Some(CiRow {
                    text: format!(
                        "{} · {}",
                        t.refs.head_name.clone().unwrap_or_else(|| "HEAD".into()),
                        t.name
                    ),
                    ci: c,
                    repo: t.path.clone(),
                })
            })
            .collect();
        let now = chrono::Utc::now().timestamp();
        let mut autos: Vec<(i64, AutoRow)> = self
            .agents
            .auto
            .list
            .iter()
            .filter(|a| a.enabled)
            .filter_map(|a| {
                if a.running() {
                    return Some((
                        0,
                        AutoRow {
                            name: a.name.clone(),
                            when: "running now".into(),
                            running: true,
                        },
                    ));
                }
                let next = a.next_run()?.timestamp();
                Some((
                    next,
                    AutoRow {
                        name: a.name.clone(),
                        when: crate::usage::when(next, now),
                        running: false,
                    },
                ))
            })
            .collect();
        autos.sort_by_key(|a| a.0);
        #[allow(unused_mut)]
        let mut signed_in = self.github.login().is_some();
        #[cfg(debug_assertions)]
        {
            signed_in |= self.demo_token;
        }
        let reviews: Vec<Review> = self
            .inbox
            .items()
            .iter()
            .filter(|i| i.section == Section::Review)
            .map(|i| Review {
                repo: i.repo.clone(),
                number: i.number,
                title: i.title.clone(),
            })
            .collect();
        let github = self.github_rows(signed_in, p);
        let linear = self.linear_rows(p);
        let installed = self.agents.installed_kinds();
        let signed_out = self.agents.signed_out(&ctx);
        let repos = self.clickup_repos();
        let choice = crate::clickup::AgentChoice {
            installed: installed.clone(),
            last_kind: self.agents.last_kind,
            last_models: self.agents.last_models.clone(),
        };
        let clickup_connected = self.clickup.connected();
        let here_busy = self.agents.here_working();
        let clickup = &mut self.clickup;
        let cu_repos = repos.clone();
        let mut d = HomeData {
            ws,
            cards,
            pickable,
            branches,
            installed,
            signed_out,
            last_kind: self.agents.last_kind,
            last_models: &self.agents.last_models,
            last_mode: self.agents.last_mode,
            usage: &self.usage.snap,
            autos: autos.into_iter().map(|a| a.1).collect(),
            ci,
            reviews,
            signed_in,
            tasks: tasks::TaskData {
                github,
                linear,
                clickup: Some(Box::new(move |ui: &mut egui::Ui| {
                    clickup.home_panel(ui, &cu_repos, &choice, 5)
                })),
            },
            repos,
            clickup_connected,
            here_busy,
        };
        let events = crate::home::ui(ui, &mut self.home, &mut d);
        drop(d);
        self.apply_home_events(events, &ctx);
    }

    /// The Dashboard (`mission.rs`): every chat of every project, live.
    pub(super) fn mission_ui(&mut self, ui: &mut egui::Ui, ws: &[Ws], ctx: &egui::Context) {
        let looks = self.project_looks();
        #[allow(unused_mut)]
        let mut pulses = self.agents.pulses();
        // dev: a demo chat's background tasks say what it waits on
        #[cfg(debug_assertions)]
        for d in self.navui.demo_chats.iter().filter(|d| d.bg > 0) {
            pulses.insert(
                d.id,
                crate::mission::Pulse {
                    doing: format!("waiting on {} background tasks · Watch the CI run", d.bg),
                    since_act: Some(4.0),
                },
            );
        }
        let (today_cost, today_messages) = self.usage.snap.iter().fold((0.0, 0), |(c, m), s| {
            (c + s.today.cost, m + s.today.messages)
        });
        let events = crate::mission::page(
            ui,
            &crate::mission::Data {
                ws,
                looks: &looks,
                pulses: &pulses,
                today_cost,
                today_messages,
            },
        );
        for e in events {
            match e {
                crate::mission::Event::OpenChat(repo, id) => self.go_chat(&repo, id, ctx),
                crate::mission::Event::PeekChat(repo, id) => self.navui.peek = Some((repo, id)),
                crate::mission::Event::Project(repo) => {
                    if let Some(i) = self.tab_of(&repo) {
                        self.go(
                            crate::nav::model::Place::Project(i, crate::nav::model::Item::Board),
                            ctx,
                        );
                    }
                }
                crate::mission::Event::Inbox => self.go(
                    crate::nav::model::Place::Home(crate::nav::model::HomeItem::Board),
                    ctx,
                ),
                crate::mission::Event::NewChat => {
                    let repo = self.tabs.get(self.active).map(|t| t.path.clone());
                    self.new_workspace(repo);
                }
            }
        }
        self.peek_ui(ctx);
    }

    /// The chat clicked on the Dashboard, in a dialog over it: read it, answer, Stop / Review /
    /// Answer from its header — the map stays behind. Esc / a click beside it closes it (what was
    /// typed stays in the chat); Open full page, or anything that needs the chat's inspector or
    /// terminal (Changes, Files, Preview, PR & CI …), goes to the chat's own page.
    fn peek_ui(&mut self, ctx: &egui::Context) {
        let Some((repo, id)) = self.navui.peek.clone() else {
            return;
        };
        if !self.agents.has(id) {
            self.navui.peek = None;
            return;
        }
        // `#` in the message box: the project's tasks (when it's open)
        let tab = self.tabs.iter().position(|t| model::same(&t.path, &repo));
        let picks = match tab {
            Some(i) if self.agents.wants_tasks(id) => self.task_picks(i),
            _ => Vec::new(),
        };
        crate::agents::workbench::set_task_picks(ctx, picks);
        let screen = ctx.content_rect();
        let size = egui::vec2(
            (screen.width() - 120.0).clamp(420.0, 960.0),
            (screen.height() - 80.0).clamp(360.0, 1100.0),
        );
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut page = false;
        let mut close = false;
        let mut acts = Vec::new();
        let resp = egui::Modal::new(egui::Id::unique("dashboard_chat_peek"))
            .backdrop_color(egui::Color32::from_black_alpha(110))
            .frame(egui::Frame::new())
            .show(ctx, |ui| {
                let p = theme::pal(ui);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect(
                    rect,
                    12.0,
                    p.base,
                    egui::Stroke::new(1.0, p.border_strong),
                    egui::StrokeKind::Outside,
                );
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(1.0))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                ui.set_clip_rect(rect.shrink(1.0));
                // the dialog's own row: whose chat, the chat's page, close
                egui::Panel::top("dashboard_chat_peek_bar")
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 8)))
                    .show(&mut ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("Dashboard · {name}"))
                                    .size(11.5)
                                    .color(p.faint),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if crate::look::button(
                                        ui,
                                        "x",
                                        "",
                                        crate::look::Kind::Secondary,
                                        true,
                                        true,
                                    )
                                    .on_hover_text("Close (Esc)")
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                    if crate::look::button(
                                        ui,
                                        "upright",
                                        "Open full page",
                                        crate::look::Kind::Secondary,
                                        true,
                                        true,
                                    )
                                    .on_hover_text(format!(
                                        "The chat's page — Changes, Files, Preview, its terminal \
                                         ({}-click a card goes there at once)",
                                        theme::shortcut("").trim_end_matches('+')
                                    ))
                                    .clicked()
                                    {
                                        page = true;
                                    }
                                },
                            );
                        });
                    });
                let (a, full) = self.agents.task_peek(&mut ui, id);
                acts = a;
                page |= full;
            });
        // Esc with text selected only clears the selection
        let selecting = crate::markdown::selected_text(ctx).is_some();
        close |= if selecting {
            resp.backdrop_response.clicked()
        } else {
            resp.should_close()
        };
        self.apply_agent_actions(acts);
        if page {
            self.navui.peek = None;
            self.go_chat(&repo, id, ctx);
        } else if close {
            self.navui.peek = None;
        }
    }

    /// Project cards: the open ones (current first), then pinned / recent ones.
    fn home_cards(&mut self, ws: &[Ws]) -> Vec<Card> {
        let now = chrono::Utc::now().timestamp();
        let live = |path: &Path| {
            ws.iter()
                .filter(|w| model::same(&w.repo, path) && w.group != Group::Done)
                .count()
        };
        let pinned_paths: Vec<PathBuf> = self
            .projects
            .iter()
            .filter(|x| x.pinned)
            .map(|x| PathBuf::from(&x.path))
            .collect();
        let pinned = |path: &Path| pinned_paths.iter().any(|x| model::same(x, path));
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        if self.active < order.len() {
            order.retain(|i| *i != self.active);
            order.insert(0, self.active);
        }
        let colors = self.tab_colors();
        let mut cards = Vec::new();
        for i in order {
            let ci = self.head_ci(i);
            let color = colors.get(i).copied().unwrap_or(egui::Color32::GRAY);
            let t = &self.tabs[i];
            let head = t.head_branch();
            cards.push(Card {
                path: t.path.clone(),
                name: t.name.clone(),
                branch: if t.refs.head_detached {
                    "detached".into()
                } else {
                    t.refs.head_name.clone().unwrap_or_default()
                },
                open: true,
                changes: t.status.staged.len() + t.status.unstaged.len(),
                ahead: head.map_or(0, |b| b.ahead),
                ci,
                agents: live(&t.path),
                when: t
                    .commits
                    .first()
                    .map(|c| model::ago(c.time, now))
                    .unwrap_or_default(),
                pinned: pinned(&t.path),
                color,
            });
        }
        for pr in tabs::sorted_projects(&self.projects).into_iter().take(12) {
            let path = PathBuf::from(&pr.path);
            if cards.iter().any(|c| model::same(&c.path, &path)) {
                continue;
            }
            let branch = self
                .launcher
                .branches
                .entry(pr.path.clone())
                .or_insert_with(|| tabs::quick_branch(&path))
                .clone()
                .unwrap_or_default();
            cards.push(Card {
                agents: live(&path),
                when: if pr.last_opened > 0 {
                    format!("opened {}", model::ago(pr.last_opened, now))
                } else {
                    String::new()
                },
                pinned: pr.pinned,
                path,
                name: pr.name(),
                branch,
                open: false,
                changes: 0,
                ahead: 0,
                ci: None,
                color: tabs::project_color(&pr.path),
            });
        }
        cards
    }

    /// GitHub issues / pull requests assigned to you (the inbox's Assigned section).
    pub(super) fn github_rows(&mut self, signed_in: bool, p: &theme::Palette) -> Rows {
        if !signed_in {
            return Rows::NotConnected(
                "Connect GitHub to see the issues and pull requests assigned to you.",
            );
        }
        if !self.inbox.loaded() {
            return match self.inbox.error() {
                Some(e) => Rows::Failed(e.to_string()),
                None => Rows::Loading,
            };
        }
        let items: Vec<crate::inbox::Item> = self
            .inbox
            .items()
            .iter()
            .filter(|i| i.section == Section::Assigned)
            .cloned()
            .collect();
        let rows = items
            .into_iter()
            .map(|i| {
                let repo = self
                    .github
                    .local_path(&i.repo, &self.projects)
                    .map(PathBuf::from);
                let title = format!("#{} {}", i.number, i.title);
                Row {
                    id: i.url.clone(),
                    key: format!("#{}", i.number),
                    title: i.title.clone(),
                    badge: Some(if i.is_pr {
                        ("PR".to_string(), p.purple)
                    } else {
                        ("issue".to_string(), p.green)
                    }),
                    state: i.repo.rsplit('/').next().unwrap_or(&i.repo).to_string(),
                    missing: repo.is_none().then(|| i.repo.clone()),
                    repo: repo.clone(),
                    pick: Pick {
                        repo,
                        title,
                        prompt: tasks::github_prompt(&i.repo, i.number, &i.title, &i.url, i.is_pr),
                        hint: None,
                    },
                }
            })
            .collect();
        Rows::Ready(rows)
    }

    /// Linear issues assigned to you.
    pub(super) fn linear_rows(&mut self, p: &theme::Palette) -> Rows {
        if !self.linear.connected() {
            return Rows::NotConnected(
                "Connect Linear (Settings → Integrations) to see the issues assigned to you.",
            );
        }
        match self.linear.home_issues() {
            None => Rows::Loading,
            Some(Err(e)) => Rows::Failed(e),
            Some(Ok(list)) => Rows::Ready(
                list.into_iter()
                    .map(|i| {
                        let color = match i.priority {
                            1 => p.red,
                            2 => p.orange,
                            3 => p.accent_hover,
                            _ => p.faint,
                        };
                        Row {
                            id: i.identifier.clone(),
                            key: i.identifier.clone(),
                            title: i.title.clone(),
                            badge: (i.priority > 0 && !i.priority_label.is_empty())
                                .then(|| (i.priority_label.clone(), color)),
                            state: i.state.clone(),
                            repo: None,
                            missing: None,
                            pick: Pick {
                                repo: None,
                                title: format!("{} {}", i.identifier, i.title),
                                prompt: tasks::linear_prompt(&i.identifier, &i.title, &i.url),
                                hint: (!i.branch.is_empty())
                                    .then(|| (i.identifier.clone(), i.branch.clone())),
                            },
                        }
                    })
                    .collect(),
            ),
        }
    }

    /// A pull request / issue from the inbox, in its local clone's GitHub view.
    pub(super) fn open_inbox_item(&mut self, repo: &str, number: u64, is_pr: bool) {
        let Some(path) = self.github.local_path(repo, &self.projects) else {
            self.notify(
                format!("{repo} isn't cloned on this computer — clone it first"),
                false,
            );
            return;
        };
        let path = PathBuf::from(path);
        if let Some(i) = self.tab_of(&path) {
            self.tabs[i].view = View::GitHub;
            let p = self.tabs[i].path.clone();
            self.hub.open_item(&p, number, is_pr);
        }
    }

    pub(super) fn apply_home_events(&mut self, events: Vec<HomeEvent>, ctx: &egui::Context) {
        for e in events {
            match e {
                HomeEvent::Start(s) => {
                    let Some(i) = self.tab_of(&s.repo) else {
                        continue;
                    };
                    if self.tabs[i].repo.is_head_unborn() {
                        self.notify(
                            "Make a first commit before starting an agent — it works on a copy of your branch".into(),
                            false,
                        );
                        continue;
                    }
                    let Some(exe) = s.kind.find() else {
                        self.notify(format!("{} isn't installed", s.kind.name()), false);
                        continue;
                    };
                    let t = &self.tabs[i];
                    self.agents.start_chat(
                        StartReq {
                            here: s.here,
                            repo: t.path.clone(),
                            repo_name: t.name.clone(),
                            base: s.base,
                            prompt: s.prompt,
                            kind: s.kind,
                            model: s.model,
                            mode: s.mode,
                            plan: s.plan,
                        },
                        exe,
                    );
                }
                HomeEvent::NewChat(repo) => self.new_workspace(repo),
                HomeEvent::OpenChat(repo, id) => self.go_chat(&repo, id, ctx),
                HomeEvent::ViewDiff(repo, id) => {
                    self.go_chat(&repo, id, ctx);
                    self.agents.show_pane(id, Pane::Changes);
                }
                HomeEvent::Act(id, act) => match self.agents.ws_action(id, act) {
                    Some(a) => self.apply_agent_actions(vec![a]),
                    None => self.notify(
                        "The project has no remote to push the branch to".into(),
                        false,
                    ),
                },
                HomeEvent::OpenProject(p) => self.go_main(&p, ctx),
                HomeEvent::OpenFolder => self.pick_folder(),
                HomeEvent::Clone => {
                    self.dialog = Some(Dialog::Clone {
                        url: String::new(),
                        parent: self.clone_parent.clone(),
                        name: String::new(),
                    })
                }
                HomeEvent::Projects(mode) => {
                    self.open_launcher();
                    self.launcher.mode = mode;
                }
                HomeEvent::Go(h) => self.go(crate::nav::model::Place::Home(h), ctx),
                HomeEvent::Automations => self.go_board(true, None, ctx),
                HomeEvent::Tasks(s) => self.go_tasks(Some(s), ctx),
                HomeEvent::OpenItem {
                    repo,
                    number,
                    is_pr,
                } => self.open_inbox_item(&repo, number, is_pr),
                HomeEvent::Usage => self.usage.open = true,
                HomeEvent::Settings => self.settings.show(super::settings::Page::Agents),
                HomeEvent::SignIn => self.github.open_signin(),
                HomeEvent::AgentSignIn(kind) => {
                    if let Err(e) = self.agents.open_signin(kind, None, None, ctx) {
                        self.notify(e, false);
                    }
                }
                HomeEvent::Ask(pick) => self.ask_on_task(pick),
                HomeEvent::Batch { one_by_one, picks } => self.start_picks(one_by_one, picks),
            }
        }
    }

    /// ✨ Ask an agent: the New chat dialog in the task's project, prefilled.
    fn ask_on_task(&mut self, pick: Pick) {
        let repo = pick.repo.clone().or_else(|| {
            self.home
                .composer
                .repo
                .clone()
                .or_else(|| self.tabs.get(self.active).map(|t| t.path.clone()))
        });
        let Some(repo) = repo else {
            self.notify("Open a project first".into(), false);
            return;
        };
        let Some(i) = self.tab_of(&repo) else {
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
        self.tabs[i].view = View::Agents;
        let base = self.base_of(i);
        let (path, name) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
        self.agents.open_new(&path, &name, &base, &pick.prompt);
        if let Some((key, branch)) = &pick.hint {
            self.agents.hint_branch(&path, key, branch);
        }
    }

    /// ▶ One by one / ⚡ Side by side: per project, one chat with Steps or a chat each.
    fn start_picks(&mut self, one_by_one: bool, picks: Vec<Pick>) {
        let installed = self.agents.installed_kinds();
        let Some(kind) = self
            .home
            .composer
            .pick_agent(&installed, self.agents.last_kind)
        else {
            self.notify(
                "Install an agent CLI first (Claude Code, Codex …)".into(),
                false,
            );
            return;
        };
        let Some(exe) = kind.find() else {
            self.notify(format!("{} isn't installed", kind.name()), false);
            return;
        };
        let model = self
            .home
            .composer
            .pick_model(kind, &self.agents.last_models);
        // keep the order, grouped by project
        let mut groups: Vec<(PathBuf, Vec<Pick>)> = Vec::new();
        for p in picks {
            let Some(r) = p.repo.clone() else { continue };
            match groups.iter_mut().find(|g| model::same(&g.0, &r)) {
                Some(g) => g.1.push(p),
                None => groups.push((r, vec![p])),
            }
        }
        let n: usize = groups.iter().map(|g| g.1.len()).sum();
        for (repo, list) in groups {
            let Some(i) = self.tab_of(&repo) else {
                continue;
            };
            if self.tabs[i].repo.is_head_unborn() {
                self.notify(
                    format!(
                        "{}: make a first commit before starting an agent",
                        self.tabs[i].name
                    ),
                    false,
                );
                continue;
            }
            let base = self.base_of(i);
            self.agents.start_batch(BatchStart {
                repo: self.tabs[i].path.clone(),
                repo_name: self.tabs[i].name.clone(),
                base,
                kind,
                exe: exe.clone(),
                model: model.clone(),
                one_by_one,
                tasks: list
                    .into_iter()
                    .map(|p| BatchTask {
                        title: p.title,
                        prompt: p.prompt,
                        hint: p.hint,
                    })
                    .collect(),
            });
        }
        if n > 0 {
            self.notify(
                match (one_by_one, n) {
                    (_, 1) => format!("{} started on the task", kind.name()),
                    (true, _) => format!("{} works through {n} tasks one by one", kind.name()),
                    (false, _) => format!("Started {n} chats side by side"),
                },
                true,
            );
        }
    }
}
