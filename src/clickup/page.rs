//! Projects → Inbox → ClickUp: the task list (filters, a checkbox per row), a task's detail
//! (✨ Ask an agent), and the start bar for ticked tasks (agent, model, project — asking which
//! project a List belongs to the first time —, write-back choices, "Do them one by one" /
//! "Start them side by side").

use super::*;
use crate::theme;
use egui::{pos2, vec2, Color32, Rect};

const ROW_H: f32 = 34.0;

impl ClickUp {
    /// Projects → Inbox → ClickUp. `repos` = known projects (path, name), the open ones first.
    pub fn ui(&mut self, ui: &mut egui::Ui, repos: &[(PathBuf, String)], agents: &AgentChoice) {
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("clickup_page")
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| self.page(ui, repos, agents),
        );
    }

    /// The token form (the page when not connected, and Settings).
    pub(super) fn token_form(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.token_input)
                    .password(true)
                    .hint_text("pk_…")
                    .desired_width(260.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let busy = matches!(self.me, Load::Busy);
            if (theme::primary_button(ui, "Connect", !busy).clicked() || enter) && !busy {
                let t = self.token_input.clone();
                self.connect(t);
            }
            if busy {
                ui.add(egui::Spinner::new().size(14.0));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("ClickUp → your avatar → Settings → Apps → API Token.")
                    .small()
                    .color(p.faint),
            );
            if ui.link(RichText::new("Get a token ↗").small()).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(TOKEN_URL));
            }
        });
        ui.label(
            RichText::new("The token stays in your system keychain.")
                .small()
                .color(p.faint),
        );
    }

    fn page(&mut self, ui: &mut egui::Ui, repos: &[(PathBuf, String)], agents: &AgentChoice) {
        let p = pal(ui);
        if !self.connected() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("✔").size(32.0).color(p.purple));
                ui.label(
                    RichText::new("ClickUp tasks")
                        .size(18.0)
                        .strong()
                        .color(p.text_strong),
                );
                ui.label(
                    RichText::new("Connect ClickUp with a personal API token to see the tasks assigned to you — tick some and an AI agent works through them.")
                        .color(p.subtext),
                );
                ui.add_space(10.0);
            });
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - 420.0) / 2.0).max(0.0));
                ui.vertical(|ui| self.token_form(ui));
            });
            if let Some((text, ok)) = &self.note {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(text).color(if *ok { p.subtext } else { p.red }));
                });
            }
            return;
        }
        if matches!(self.me, Load::Busy) && self.teams.done().is_none() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new("Connecting to ClickUp…").color(p.faint));
            });
            return;
        }
        if let Load::Failed(e) = &self.me {
            ui.label(RichText::new(e).color(p.red));
            ui.add_space(6.0);
            self.token_form(ui);
            return;
        }
        self.refresh_list();
        if let Some(id) = self.selected.clone() {
            self.detail_ui(ui, &id, repos);
            return;
        }
        self.toolbar(ui);
        ui.add_space(6.0);
        let visible = self.visible();
        self.link_banner(ui, &visible);
        let ticked = self.ticked_tasks();
        // room for the start bar (its height last frame: the project question makes it taller)
        let bar_h = if ticked.is_empty() {
            0.0
        } else {
            self.bar.height.max(150.0) + 8.0
        };
        self.list_ui(ui, &visible, bar_h);
        if !ticked.is_empty() {
            ui.add_space(8.0);
            self.start_bar(ui, &ticked, repos, agents);
        }
    }

    /// The list, read again every 5 minutes while shown (and when the query changes).
    fn refresh_list(&mut self) {
        if let Some(q) = self.query() {
            let stale = self.tasks.as_ref().is_none_or(|(cur, at, l)| {
                *cur != q || (!matches!(l, Load::Busy) && at.elapsed() > Duration::from_secs(300))
            });
            if stale && !self.demo {
                self.load_list(q.clone());
            }
            self.want_spaces(&q.team);
            if let Some(sp) = &q.space {
                self.want_lists(sp);
            }
        }
    }

    /// Home → Tasks → ClickUp: the tasks of the ClickUp page (same filters, same ticks) in a
    /// compact list and, with some ticked, the page's own start bar (agent, model, project —
    /// asking which project a List belongs to the first time —, "Do them one by one" / "Start
    /// them side by side"). Returns true when the full page should open (a row's detail, connect).
    pub fn home_panel(
        &mut self,
        ui: &mut egui::Ui,
        repos: &[(PathBuf, String)],
        agents: &AgentChoice,
        rows: usize,
    ) -> bool {
        let p = pal(ui);
        let mut open_page = false;
        ui.push_id("clickup_home", |ui| {
            if !self.connected() {
                ui.label(
                    RichText::new("Connect ClickUp to see the tasks assigned to you.")
                        .small()
                        .color(p.faint),
                );
                if ui.link(RichText::new("Connect ClickUp…").small()).clicked() {
                    open_page = true;
                }
                return;
            }
            if let Load::Failed(e) = &self.me {
                ui.label(RichText::new(e).small().color(p.red));
                return;
            }
            self.refresh_list();
            match self.tasks.as_ref().map(|(_, _, l)| l) {
                None | Some(Load::Idle) | Some(Load::Busy) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(RichText::new("Loading tasks…").small().color(p.faint));
                    });
                    return;
                }
                Some(Load::Failed(e)) => {
                    ui.label(RichText::new(e).small().color(p.red));
                    return;
                }
                Some(Load::Done(_)) => {}
            }
            let shown = self.visible();
            if shown.is_empty() {
                ui.label(
                    RichText::new("Nothing assigned to you in ClickUp.")
                        .small()
                        .color(p.faint),
                );
            }
            let numbered = self.ticked.len() > 1;
            let mut toggle: Option<String> = None;
            let h =
                (HOME_ROW_H + ui.spacing().item_spacing.y) * shown.len().min(rows.max(1)) as f32;
            egui::ScrollArea::vertical()
                .id_salt("clickup_home_list")
                .auto_shrink([false, true])
                .max_height(h)
                .min_scrolled_height(h)
                .show_rows(ui, HOME_ROW_H, shown.len(), |ui, range| {
                    for t in &shown[range] {
                        let order = self.ticked.iter().position(|x| x == &t.id).map(|i| i + 1);
                        let (row, check) = home_row(ui, t, order, numbered);
                        if check.clicked() {
                            toggle = Some(t.id.clone());
                        } else if row
                            .on_hover_text(
                                "Click for the task · tick the box to hand it to an agent",
                            )
                            .clicked()
                        {
                            if !self.details.contains_key(&t.id) && !self.demo {
                                self.load_detail(&t.id);
                            }
                            self.selected = Some(t.id.clone());
                            open_page = true;
                        }
                    }
                });
            if let Some(id) = toggle {
                self.toggle(&id);
            }
            let ticked = self.ticked_tasks();
            if !ticked.is_empty() {
                ui.add_space(6.0);
                self.start_bar(ui, &ticked, repos, agents);
            }
        });
        open_page
    }

    /// Loaded tasks that pass the status / text filters.
    fn visible(&self) -> Vec<Task> {
        let Some((_, _, Load::Done(all))) = &self.tasks else {
            return Vec::new();
        };
        let q = self.filter.search.trim().to_lowercase();
        all.iter()
            .filter(|t| self.in_project(t))
            .filter(|t| match &self.filter.status {
                StatusFilter::Open => !t.status.finished(),
                StatusFilter::All => true,
                StatusFilter::Named(n) => t.status.name.eq_ignore_ascii_case(n),
            })
            .filter(|t| {
                q.is_empty()
                    || t.name.to_lowercase().contains(&q)
                    || t.key().to_lowercase().contains(&q)
                    || t.list.name.to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    /// On a project's Tasks page: the task's List (or space) is linked to this project or to no
    /// project yet (only Lists linked to *another* project are left out). Everywhere else: all.
    /// Hiding unlinked Lists would leave a new project's page empty for good — a List gets
    /// linked when one of its tasks starts, which needs the task on screen.
    fn in_project(&self, t: &Task) -> bool {
        self.project.as_ref().is_none_or(|p| {
            self.cfg.scope(&t.list.id, &t.space, p) != crate::clickup::Scope::Elsewhere
        })
    }

    /// Loaded tasks (passing the status / text filters) left out of this project's page because
    /// their List belongs to another project.
    fn hidden_elsewhere(&self) -> usize {
        let (Some(p), Some((_, _, Load::Done(all)))) = (&self.project, &self.tasks) else {
            return 0;
        };
        all.iter()
            .filter(|t| self.cfg.scope(&t.list.id, &t.space, p) == crate::clickup::Scope::Elsewhere)
            .count()
    }

    /// Lists among `shown` not linked to any project (for "Link to this project"), first seen first.
    fn unlinked_lists<'a>(&self, shown: &'a [Task]) -> Vec<&'a Task> {
        let Some(p) = &self.project else {
            return Vec::new();
        };
        let mut out: Vec<&Task> = Vec::new();
        for t in shown {
            if self.cfg.scope(&t.list.id, &t.space, p) == crate::clickup::Scope::Unlinked
                && !out.iter().any(|o| o.list.id == t.list.id)
            {
                out.push(t);
            }
        }
        out
    }

    /// On a project's page: "These Lists aren't linked to a project yet — Link here".
    fn link_banner(&mut self, ui: &mut egui::Ui, shown: &[Task]) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let lists: Vec<Task> = self.unlinked_lists(shown).into_iter().cloned().collect();
        if lists.is_empty() {
            return;
        }
        let p = pal(ui);
        let name = project
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut link: Option<Task> = None;
        egui::Frame::new()
            .fill(p.raised)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Not linked to a project yet — link a List so its tasks always open in {name}:"
                        ))
                        .small()
                        .color(p.subtext),
                    );
                    for t in lists.iter().take(4) {
                        if ui
                            .small_button(format!("Link “{}” here", t.list.name))
                            .on_hover_text(format!(
                                "Tasks of the ClickUp list “{}” work in {name} (change it in Settings → Integrations → ClickUp)",
                                t.list.name
                            ))
                            .clicked()
                        {
                            link = Some(t.clone());
                        }
                    }
                    if lists.len() > 4 {
                        ui.label(RichText::new(format!("+{} more", lists.len() - 4)).small().color(p.faint));
                    }
                });
            });
        ui.add_space(6.0);
        if let Some(t) = link {
            self.map_repo(&t, project, false);
        }
    }

    /// Open tasks loaded so far, every project (Home's menu).
    pub fn count_all(&self) -> Option<usize> {
        match &self.tasks {
            Some((_, _, Load::Done(all))) => {
                Some(all.iter().filter(|t| !t.status.finished()).count())
            }
            _ => None,
        }
    }

    /// Open tasks loaded so far whose List is mapped to `project` (the menu's "CU 6").
    pub fn count_for(&self, project: &std::path::Path) -> Option<usize> {
        let Some((_, _, Load::Done(all))) = &self.tasks else {
            return None;
        };
        Some(
            all.iter()
                .filter(|t| !t.status.finished())
                .filter(|t| {
                    self.cfg
                        .repo_for(&t.list.id, &t.space)
                        .is_some_and(|r| crate::shell::model::same(r, project))
                })
                .count(),
        )
    }

    /// Ticked tasks (in tick order) that are still in the loaded list.
    fn ticked_tasks(&mut self) -> Vec<Task> {
        let Some((_, _, Load::Done(all))) = &self.tasks else {
            return Vec::new();
        };
        let out: Vec<Task> = self
            .ticked
            .iter()
            .filter_map(|id| all.iter().find(|t| &t.id == id).cloned())
            .collect();
        if out.len() != self.ticked.len() {
            self.ticked.retain(|id| out.iter().any(|t| &t.id == id));
        }
        out
    }

    fn toggle(&mut self, id: &str) {
        match self.ticked.iter().position(|x| x == id) {
            Some(i) => {
                self.ticked.remove(i);
            }
            None => self.ticked.push(id.to_string()),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let all: Vec<Task> = match &self.tasks {
            Some((_, _, Load::Done(v))) => v.clone(),
            _ => Vec::new(),
        };
        ui.horizontal(|ui| {
            let mut idx = usize::from(!self.filter.mine);
            ui.push_id("cu_scope", |ui| {
                if theme::segmented(ui, &["Assigned to me", "Everyone"], &mut idx) {
                    self.filter.mine = idx == 0;
                }
            });
            // workspace (only when there are several)
            let teams = self.teams.done().cloned().unwrap_or_default();
            if teams.len() > 1 {
                let cur = self.team().map(|t| t.name).unwrap_or_default();
                egui::ComboBox::from_id_salt("cu_team")
                    .selected_text(cur)
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for t in &teams {
                            let on = self.team().is_some_and(|c| c.id == t.id);
                            if ui.selectable_label(on, &t.name).clicked() {
                                self.cfg.team = Some(t.id.clone());
                                self.filter.space = None;
                                self.filter.list = None;
                            }
                        }
                    });
            }
            // space
            let spaces: Vec<Space> = self
                .team()
                .and_then(|t| self.spaces.get(&t.id))
                .and_then(Load::done)
                .cloned()
                .unwrap_or_default();
            let space_name = |id: &str| {
                spaces
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| format!("Space {id}"))
            };
            egui::ComboBox::from_id_salt("cu_space")
                .selected_text(match &self.filter.space {
                    Some(id) => space_name(id),
                    None => "All spaces".into(),
                })
                .width(120.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.filter.space.is_none(), "All spaces")
                        .clicked()
                    {
                        self.filter.space = None;
                        self.filter.list = None;
                    }
                    for s in &spaces {
                        let on = self.filter.space.as_ref() == Some(&s.id);
                        if ui.selectable_label(on, &s.name).clicked() {
                            self.filter.space = Some(s.id.clone());
                            self.filter.list = None;
                        }
                    }
                });
            // list: the space's lists, else those of the loaded tasks
            let mut lists: Vec<Place> = self
                .filter
                .space
                .as_ref()
                .and_then(|s| self.lists.get(s))
                .and_then(Load::done)
                .cloned()
                .unwrap_or_default();
            if lists.is_empty() {
                for t in &all {
                    if !t.list.id.is_empty() && !lists.iter().any(|l| l.id == t.list.id) {
                        lists.push(t.list.clone());
                    }
                }
            }
            let list_name = |id: &str| {
                lists
                    .iter()
                    .find(|l| l.id == id)
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| format!("List {id}"))
            };
            egui::ComboBox::from_id_salt("cu_list")
                .selected_text(match &self.filter.list {
                    Some(id) => list_name(id),
                    None => "All lists".into(),
                })
                .width(130.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.filter.list.is_none(), "All lists")
                        .clicked()
                    {
                        self.filter.list = None;
                    }
                    for l in &lists {
                        let on = self.filter.list.as_ref() == Some(&l.id);
                        if ui.selectable_label(on, &l.name).clicked() {
                            self.filter.list = Some(l.id.clone());
                        }
                    }
                });
            // status: open (default), everything, or one status by name
            let mut names: Vec<String> = Vec::new();
            for t in &all {
                if !t.status.name.is_empty()
                    && !names.iter().any(|n| n.eq_ignore_ascii_case(&t.status.name))
                {
                    names.push(t.status.name.clone());
                }
            }
            egui::ComboBox::from_id_salt("cu_status")
                .selected_text(match &self.filter.status {
                    StatusFilter::Open => "Open".to_string(),
                    StatusFilter::All => "All, closed too".to_string(),
                    StatusFilter::Named(n) => n.clone(),
                })
                .width(110.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.status, StatusFilter::Open, "Open");
                    ui.selectable_value(
                        &mut self.filter.status,
                        StatusFilter::All,
                        "All, closed too",
                    );
                    if !names.is_empty() {
                        ui.separator();
                    }
                    for n in names {
                        let v = StatusFilter::Named(n.clone());
                        ui.selectable_value(&mut self.filter.status, v, n);
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⟳").on_hover_text("Refresh").clicked() && !self.demo {
                    if let Some(q) = self.query() {
                        self.load_list(q);
                    }
                }
                if let Some(u) = self.me.done() {
                    ui.label(RichText::new(&u.name).small().color(p.faint));
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let visible = self.visible();
            let n_vis = visible.len();
            let all_on = n_vis > 0 && visible.iter().all(|t| self.ticked.contains(&t.id));
            let some_on = visible.iter().any(|t| self.ticked.contains(&t.id));
            let (rect, r) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::click());
            paint_check(
                ui.painter(),
                rect.center(),
                all_on,
                some_on && !all_on,
                None,
                p,
            );
            if r.on_hover_text(if all_on {
                "Untick the tasks shown"
            } else {
                "Tick every task shown"
            })
            .clicked()
            {
                if all_on {
                    self.ticked
                        .retain(|id| !visible.iter().any(|t| &t.id == id));
                } else {
                    for t in &visible {
                        if !self.ticked.contains(&t.id) {
                            self.ticked.push(t.id.clone());
                        }
                    }
                }
            }
            let shown = match &self.tasks {
                Some((_, _, Load::Done(_))) => format!("{n_vis} task(s)"),
                _ => String::new(),
            };
            let ticked = if self.ticked.is_empty() {
                String::new()
            } else {
                format!(" · {} ticked", self.ticked.len())
            };
            ui.label(RichText::new(format!("{shown}{ticked}")).color(p.subtext));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter.search)
                        .hint_text("🔍  Filter tasks")
                        .desired_width(240.0),
                );
            });
        });
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, shown: &[Task], bar_h: f32) {
        let p = pal(ui);
        match self.tasks.as_ref().map(|(_, _, l)| l) {
            None | Some(Load::Idle) | Some(Load::Busy) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Loading tasks…").color(p.faint));
                });
                return;
            }
            Some(Load::Failed(e)) => {
                ui.label(RichText::new(e).color(p.red));
                return;
            }
            Some(Load::Done(_)) => {}
        }
        if shown.is_empty() {
            ui.label(
                RichText::new(if self.filter.mine {
                    "Nothing assigned to you here."
                } else {
                    "No tasks here."
                })
                .color(p.faint),
            );
            let hidden = self.hidden_elsewhere();
            if hidden > 0 {
                ui.label(
                    RichText::new(format!(
                        "{hidden} task(s) left out: their Lists are linked to other projects (Settings → Integrations → ClickUp)."
                    ))
                    .small()
                    .color(p.faint),
                );
            }
            return;
        }
        let numbered = self.ticked.len() > 1;
        let mut toggle: Option<String> = None;
        let mut open: Option<String> = None;
        let max_h = (ui.available_height() - bar_h).max(ROW_H * 3.0);
        egui::ScrollArea::vertical()
            .id_salt("clickup_list")
            .auto_shrink([false, true])
            .max_height(max_h)
            .show_rows(ui, ROW_H, shown.len(), |ui, range| {
                for t in &shown[range] {
                    let order = self.ticked.iter().position(|x| x == &t.id).map(|i| i + 1);
                    let (row, check) = task_row(ui, t, order, numbered);
                    if check.clicked() {
                        toggle = Some(t.id.clone());
                    } else if row.clicked() {
                        open = Some(t.id.clone());
                    }
                }
            });
        if let Some(id) = toggle {
            self.toggle(&id);
        }
        if let Some(id) = open {
            if !self.details.contains_key(&id) && !self.demo {
                self.load_detail(&id);
            }
            self.selected = Some(id);
        }
    }

    /// The projects ticked tasks go to; the first List without one (asked about first).
    fn repos_of(
        &self,
        tasks: &[Task],
        repos: &[(PathBuf, String)],
    ) -> (Vec<(Task, PathBuf)>, Option<Task>) {
        let mut out = Vec::new();
        for t in tasks {
            match self.cfg.repo_for(&t.list.id, &t.space) {
                Some(r) if repos.iter().any(|(p, _)| p == r) || r.exists() => {
                    out.push((t.clone(), r.clone()))
                }
                _ => return (out, Some(t.clone())),
            }
        }
        (out, None)
    }

    fn space_name(&self, id: &str) -> Option<String> {
        let team = self.team()?;
        self.spaces
            .get(&team.id)
            .and_then(Load::done)?
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.clone())
    }

    /// Remember `repo` for a task's List (or its whole Space).
    fn map_repo(&mut self, t: &Task, repo: PathBuf, whole_space: bool) {
        let space = self.space_name(&t.space).unwrap_or_default();
        if whole_space && !t.space.is_empty() {
            self.cfg.set_space_repo(SpaceRepo {
                space_id: t.space.clone(),
                space,
                repo,
            });
        } else {
            self.cfg.set_list_repo(ListRepo {
                list_id: t.list.id.clone(),
                list: t.list.name.clone(),
                space_id: t.space.clone(),
                space,
                repo,
            });
        }
    }

    fn start_bar(
        &mut self,
        ui: &mut egui::Ui,
        ticked: &[Task],
        repos: &[(PathBuf, String)],
        agents: &AgentChoice,
    ) {
        let p = pal(ui);
        for t in ticked {
            self.want_statuses(&t.list.id);
        }
        let repo_name = |path: &PathBuf| {
            repos
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| {
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
        };
        let (mapped, unmapped) = self.repos_of(ticked, repos);
        let mut start: Option<bool> = None;
        let frame = egui::Frame::new()
            .fill(p.raised)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // what's ticked
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if ticked.len() == 1 {
                            "1 task ticked".to_string()
                        } else {
                            format!("{} tasks ticked", ticked.len())
                        })
                        .strong()
                        .color(p.text_strong),
                    );
                    let keys: Vec<String> = ticked.iter().map(|t| t.key()).collect();
                    ui.add(
                        egui::Label::new(RichText::new(keys.join(" · ")).small().color(p.subtext))
                            .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Clear").clicked() {
                            self.ticked.clear();
                        }
                    });
                });
                ui.add_space(4.0);
                // agent · model · project (wraps in a narrow place, e.g. Home's Tasks panel)
                ui.horizontal_wrapped(|ui| {
                    let installed: Vec<AgentKind> = agents
                        .installed
                        .iter()
                        .filter(|(_, ok)| *ok)
                        .map(|(k, _)| *k)
                        .collect();
                    let kind = self
                        .bar
                        .kind
                        .filter(|k| installed.contains(k))
                        .or_else(|| installed.contains(&agents.last_kind).then_some(agents.last_kind))
                        .or_else(|| installed.first().copied());
                    match kind {
                        None => {
                            ui.label(
                                RichText::new("No agent CLI is installed — see the Agents view")
                                    .color(p.yellow),
                            );
                        }
                        Some(kind) => {
                            ui.label(RichText::new("Agent").color(p.subtext));
                            egui::ComboBox::from_id_salt("cu_agent")
                                .selected_text(kind.name())
                                .width(120.0)
                                .show_ui(ui, |ui| {
                                    for k in &installed {
                                        if ui.selectable_label(*k == kind, k.name()).clicked() {
                                            self.bar.kind = Some(*k);
                                            self.bar.model = None;
                                        }
                                    }
                                });
                            let models = crate::prompts::models(kind);
                            let last = agents
                                .last_models
                                .iter()
                                .rev()
                                .find(|(k, _)| *k == kind)
                                .map(|(_, m)| m.clone())
                                .unwrap_or_default();
                            let model = self.bar.model.get_or_insert(last);
                            egui::ComboBox::from_id_salt("cu_model")
                                .selected_text(
                                    models
                                        .iter()
                                        .find(|m| m.0 == model.as_str())
                                        .map(|m| m.1.to_string())
                                        .unwrap_or_else(|| {
                                            if model.is_empty() {
                                                "Default model".into()
                                            } else {
                                                model.clone()
                                            }
                                        }),
                                )
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    for (v, label) in models {
                                        ui.selectable_value(model, v.to_string(), *label);
                                    }
                                    ui.separator();
                                    ui.label(RichText::new("Other model id:").small().weak());
                                    ui.text_edit_singleline(model);
                                });
                            self.bar.kind = Some(kind);
                        }
                    }
                    // project(s)
                    if unmapped.is_none() {
                        ui.separator();
                        let mut used: Vec<(PathBuf, usize)> = Vec::new();
                        for (_, r) in &mapped {
                            match used.iter_mut().find(|(p, _)| p == r) {
                                Some((_, n)) => *n += 1,
                                None => used.push((r.clone(), 1)),
                            }
                        }
                        ui.label(RichText::new("Project").color(p.subtext));
                        let label = match used.as_slice() {
                            [(r, _)] => repo_name(r),
                            _ => used
                                .iter()
                                .map(|(r, n)| format!("{} ({n})", repo_name(r)))
                                .collect::<Vec<_>>()
                                .join(", "),
                        };
                        let menu = ui.add(egui::Button::new(format!("{label} ⏷")).truncate());
                        egui::Popup::menu(&menu).show(|ui| {
                            ui.set_min_width(260.0);
                            ui.label(
                                RichText::new("Each ClickUp list works in its project:")
                                    .small()
                                    .color(p.subtext),
                            );
                            let mut seen: Vec<String> = Vec::new();
                            for (t, r) in &mapped {
                                if seen.contains(&t.list.id) {
                                    continue;
                                }
                                seen.push(t.list.id.clone());
                                ui.menu_button(format!("{} → {}", t.list.name, repo_name(r)), |ui| {
                                    for (path, name) in repos {
                                        if ui.selectable_label(path == r, name).clicked() {
                                            self.map_repo(t, path.clone(), false);
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                    }
                });
                // the first List with no project: ask
                if let Some(t) = &unmapped {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(theme::alpha(p.yellow, 0.12))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Which project is the ClickUp list “{}” in?",
                                        t.list.name
                                    ))
                                    .color(p.text),
                                );
                                // on a project's Tasks page: that project, one click
                                if let Some(here) = self.project.clone() {
                                    let name = repos
                                        .iter()
                                        .find(|(r, _)| crate::shell::model::same(r, &here))
                                        .map(|(_, n)| n.clone())
                                        .unwrap_or_else(|| here.display().to_string());
                                    if theme::primary_button(ui, &format!("Use {name}"), true)
                                        .on_hover_text("Link this list to the project whose Tasks page this is")
                                        .clicked()
                                    {
                                        let whole = self.bar.whole_space;
                                        self.map_repo(t, here, whole);
                                    }
                                    ui.label(RichText::new("or").color(p.faint));
                                }
                                egui::ComboBox::from_id_salt("cu_map_repo")
                                    .selected_text("Pick a project…")
                                    .width(170.0)
                                    .show_ui(ui, |ui| {
                                        for (path, name) in repos {
                                            if ui.selectable_label(false, name).clicked() {
                                                let whole = self.bar.whole_space;
                                                self.map_repo(t, path.clone(), whole);
                                            }
                                        }
                                    });
                                let space = self
                                    .space_name(&t.space)
                                    .map(|n| format!("every list of the space “{n}”"))
                                    .unwrap_or_else(|| "every list of its space".into());
                                ui.checkbox(&mut self.bar.whole_space, space)
                                    .on_hover_text("Remember the project for the whole space (a list can still have its own)");
                            });
                            ui.label(
                                RichText::new("FoxGit remembers it — change it in Settings → Integrations → ClickUp.")
                                    .small()
                                    .color(p.faint),
                            );
                        });
                }
                ui.add_space(4.0);
                // write-back
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.cfg.move_status, "Move to")
                        .on_hover_text("Set the task's status when its agent starts on it");
                    ui.add_enabled_ui(self.cfg.move_status, |ui| self.status_picker(ui, ticked));
                    ui.label(RichText::new("when it starts").color(p.text));
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.cfg.tick, "Tick finished checklist items")
                        .on_hover_text("The agent lists the checklist items it finished; FoxGit ticks those (exact matches only)");
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.cfg.comment, "Comment when done")
                        .on_hover_text("A short comment: agent, branch, files changed — and the pull request link when one is opened");
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let ready = unmapped.is_none() && self.bar.kind.is_some() && self.preparing.is_none();
                    let one_repo = mapped
                        .iter()
                        .all(|(_, r)| Some(r) == mapped.first().map(|(_, r)| r));
                    if ticked.len() == 1 {
                        if theme::primary_button(ui, "▶  Start", ready)
                            .on_hover_text("A chat for this task, in its own copy of the project")
                            .clicked()
                        {
                            start = Some(false);
                        }
                    } else {
                        if theme::primary_button(ui, "▶  Do them one by one", ready && one_repo)
                            .on_hover_text("One chat works through them in the order you ticked them; a failed one pauses the rest")
                            .on_disabled_hover_text(if one_repo {
                                "Answer the question above first"
                            } else {
                                "One by one works in one project — these tasks are in several"
                            })
                            .clicked()
                        {
                            start = Some(true);
                        }
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new("Start them side by side").min_size(vec2(0.0, 28.0)),
                            )
                            .on_hover_text("A chat per task, each in its own copy and branch, all at once")
                            .clicked()
                        {
                            start = Some(false);
                        }
                    }
                    if self.preparing.is_some() {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new("Reading the tasks from ClickUp…").color(p.faint));
                    } else if let Some((text, ok)) = &self.note {
                        ui.label(
                            RichText::new(text)
                                .small()
                                .color(if *ok { p.subtext } else { p.red }),
                        );
                    } else if ticked.len() > 1 {
                        ui.label(
                            RichText::new("one by one = in the order you ticked them (1, 2, 3 …)")
                                .small()
                                .color(p.faint),
                        );
                    }
                });
            });
        self.bar.height = frame.response.rect.height();
        if let (Some(one_by_one), Some(kind)) = (start, self.bar.kind) {
            let model = self.bar.model.clone().unwrap_or_default();
            self.start(one_by_one, kind, model, mapped);
        }
    }

    /// "Move to [status ▾]": the status per list of the ticked tasks (remembered per list).
    fn status_picker(&mut self, ui: &mut egui::Ui, ticked: &[Task]) {
        let mut lists: Vec<Place> = Vec::new();
        for t in ticked {
            if !lists.iter().any(|l| l.id == t.list.id) {
                lists.push(t.list.clone());
            }
        }
        let label_for = |me: &Self, list: &str| -> String {
            match me.cfg.status_for(list) {
                Some("") => "don't move".into(),
                Some(s) => s.to_string(),
                None => match me.statuses.get(list) {
                    Some(Load::Done(v)) => work::choose_progress(v)
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "don't move".into()),
                    Some(Load::Failed(_)) => "don't move".into(),
                    _ => "…".into(),
                },
            }
        };
        let label = match lists.as_slice() {
            [one] => label_for(self, &one.id),
            _ => {
                let names: Vec<String> = lists.iter().map(|l| label_for(self, &l.id)).collect();
                if names.iter().all(|n| *n == names[0]) {
                    names[0].clone()
                } else {
                    "a status per list".into()
                }
            }
        };
        let btn = ui.button(format!("{label} ⏷"));
        egui::Popup::menu(&btn).show(|ui| {
            ui.set_min_width(240.0);
            for l in &lists {
                if lists.len() > 1 {
                    ui.label(RichText::new(&l.name).small().strong());
                }
                match self.statuses.get(&l.id) {
                    Some(Load::Done(v)) => {
                        let v = v.clone();
                        let cur = label_for(self, &l.id);
                        for s in v.iter().filter(|s| !s.finished()) {
                            if ui
                                .selectable_label(cur.eq_ignore_ascii_case(&s.name), &s.name)
                                .clicked()
                            {
                                self.cfg.set_status(&l.id, &s.name);
                            }
                        }
                        if ui
                            .selectable_label(cur == "don't move", "Don't move")
                            .clicked()
                        {
                            self.cfg.set_status(&l.id, "");
                        }
                    }
                    Some(Load::Failed(e)) => {
                        ui.label(RichText::new(e).small().color(pal(ui).red));
                    }
                    _ => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0));
                            ui.label(RichText::new("Reading the statuses…").small());
                        });
                    }
                }
                if lists.len() > 1 {
                    ui.separator();
                }
            }
        });
    }

    fn detail_ui(&mut self, ui: &mut egui::Ui, id: &str, repos: &[(PathBuf, String)]) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            if ui.button("← Tasks").clicked() {
                self.selected = None;
            }
        });
        if self.selected.is_none() {
            return;
        }
        ui.add_space(6.0);
        let d = match self.details.get(id) {
            None | Some(Load::Idle) | Some(Load::Busy) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Loading the task…").color(p.faint));
                });
                return;
            }
            Some(Load::Failed(e)) => {
                ui.label(RichText::new(e).color(p.red));
                if ui.button("Try again").clicked() {
                    self.load_detail(id);
                }
                return;
            }
            Some(Load::Done(d)) => d.clone(),
        };
        let t = &d.task;
        self.want_statuses(&t.list.id);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t.key()).monospace().color(p.faint));
            status_pill(ui, &t.status);
            if t.priority > 0 {
                ui.label(
                    RichText::new(format!("● {}", t.priority_label))
                        .small()
                        .color(priority_color(t.priority, p)),
                );
            }
            if let Some((due, late)) = t.due.map(due_text) {
                ui.label(RichText::new(format!("due {due}")).small().color(if late {
                    p.red
                } else {
                    p.subtext
                }));
            }
            if !t.assignees.is_empty() {
                ui.label(
                    RichText::new(format!("· {}", t.assignees.join(", ")))
                        .small()
                        .color(p.subtext),
                );
            }
            let mut place = t.list.name.clone();
            if !t.folder.name.is_empty() && !t.folder.name.eq_ignore_ascii_case("hidden") {
                place = format!("{} / {place}", t.folder.name);
            }
            ui.label(RichText::new(format!("· {place}")).small().color(p.faint));
        });
        ui.label(
            RichText::new(&t.name)
                .size(18.0)
                .strong()
                .color(p.text_strong),
        );
        ui.add_space(6.0);
        // ✨ Ask an agent, in the list's project (or one picked here)
        let mapped = self.cfg.repo_for(&t.list.id, &t.space).cloned();
        let open = |r: &PathBuf| repos.iter().any(|(p, _)| p == r);
        if self.repo_for_task.as_deref() != Some(t.id.as_str())
            || !self.repo.as_ref().is_some_and(open)
        {
            self.repo = mapped
                .clone()
                .filter(open)
                .or_else(|| self.repo.clone().filter(open))
                .or_else(|| repos.first().map(|(p, _)| p.clone()));
            self.repo_for_task = Some(t.id.clone());
        }
        ui.horizontal_wrapped(|ui| {
            let ask = ui.add_enabled(
                self.repo.is_some(),
                egui::Button::new(RichText::new("✨ Ask an agent").strong().color(p.on_accent))
                    .fill(p.accent)
                    .stroke(egui::Stroke::NONE)
                    .min_size(vec2(0.0, 28.0)),
            );
            if ask
                .on_hover_text(format!(
                    "A new agent chat with this task as its first message, on the branch {}",
                    work::branch_for(t)
                ))
                .on_disabled_hover_text("Open the project first")
                .clicked()
            {
                if let Some(repo) = self.repo.clone() {
                    if mapped.is_none() {
                        self.map_repo(t, repo.clone(), false);
                    }
                    let statuses = self
                        .statuses
                        .get(&t.list.id)
                        .and_then(Load::done)
                        .cloned()
                        .unwrap_or_default();
                    let target =
                        work::status_target(&t.status, &statuses, self.cfg.status_for(&t.list.id));
                    let prep = work::prepare(
                        &d,
                        target.as_deref(),
                        work::WriteOpts {
                            move_status: self.cfg.move_status,
                            tick: self.cfg.tick,
                            comment: self.cfg.comment,
                        },
                    );
                    self.events.push(Event::AskAgent {
                        repo,
                        prompt: prep.prompt,
                        branch: prep.branch,
                        link: prep.link,
                    });
                }
            }
            let current = repos
                .iter()
                .find(|(p, _)| Some(p) == self.repo.as_ref())
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| "no project".into());
            egui::ComboBox::from_id_salt("cu_detail_repo")
                .selected_text(format!("in {current}"))
                .show_ui(ui, |ui| {
                    for (path, name) in repos {
                        ui.selectable_value(&mut self.repo, Some(path.clone()), name);
                    }
                });
            let on = self.ticked.contains(&t.id);
            if ui
                .selectable_label(on, if on { "✔ Ticked" } else { "Tick" })
                .on_hover_text("Tick it to start it with other tasks (one by one / side by side)")
                .clicked()
            {
                self.toggle(&t.id);
            }
            let branch = work::branch_for(t);
            if ui
                .button("Copy branch name")
                .on_hover_text(&branch)
                .clicked()
            {
                ui.ctx().copy_text(branch.clone());
                self.copied = Some(Instant::now());
            }
            if ui.button("Open in ClickUp ↗").clicked() {
                let url = if t.url.is_empty() {
                    task_url(&t.id)
                } else {
                    t.url.clone()
                };
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            if let Some(at) = self.copied.filter(|c| c.elapsed() < Duration::from_secs(3)) {
                ui.label(
                    RichText::new(format!("✔ copied {branch}"))
                        .small()
                        .color(p.green),
                );
                ui.ctx()
                    .request_repaint_after(Duration::from_secs(3).saturating_sub(at.elapsed()));
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt(("clickup_detail", id))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(p.surface0)
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if d.markdown.trim().is_empty() {
                            ui.label(RichText::new("No description.").color(p.faint));
                        } else {
                            crate::markdown::show(ui, &d.markdown);
                        }
                    });
                for c in &d.checklists {
                    ui.add_space(10.0);
                    let done = c.items.iter().filter(|i| i.resolved).count();
                    ui.label(
                        RichText::new(format!(
                            "{} ({done}/{})",
                            c.name.to_uppercase(),
                            c.items.len()
                        ))
                        .small()
                        .strong()
                        .color(p.faint),
                    );
                    for it in &c.items {
                        ui.horizontal(|ui| {
                            ui.add_space(it.depth as f32 * 18.0);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                            paint_check(ui.painter(), rect.center(), it.resolved, false, None, p);
                            ui.label(RichText::new(&it.name).color(if it.resolved {
                                p.faint
                            } else {
                                p.text
                            }));
                        });
                    }
                }
                if !d.subtasks.is_empty() {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("SUBTASKS ({})", d.subtasks.len()))
                            .small()
                            .strong()
                            .color(p.faint),
                    );
                    for s in &d.subtasks {
                        ui.horizontal(|ui| {
                            status_pill(ui, &s.status);
                            ui.label(RichText::new(&s.name).color(p.text));
                        });
                    }
                }
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("LATEST COMMENTS ({})", d.comments.len()))
                        .small()
                        .strong()
                        .color(p.faint),
                );
                for c in d.comments.iter().take(10) {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&c.author).strong().color(p.text_strong));
                        if let Some(ms) = c.date {
                            ui.label(RichText::new(ago_ms(ms)).small().color(p.faint));
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(&c.text).color(p.text)).wrap());
                }
            });
    }
}

fn priority_color(n: u8, p: &theme::Palette) -> Color32 {
    match n {
        1 => p.red,
        2 => p.yellow,
        3 => p.blue,
        _ => p.faint,
    }
}

pub(super) fn hex(c: &str) -> Option<Color32> {
    let c = c.strip_prefix('#')?;
    let c = if c.len() == 3 {
        c.chars().flat_map(|x| [x, x]).collect::<String>()
    } else {
        c.to_string()
    };
    if c.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(&c, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// A status colour that reads on this theme (ClickUp's greys are too light on white).
fn readable(c: Color32, p: &theme::Palette) -> Color32 {
    let l = (0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32) / 255.0;
    if !p.dark && l > 0.62 {
        Color32::from_rgb(
            (c.r() as f32 * 0.55) as u8,
            (c.g() as f32 * 0.55) as u8,
            (c.b() as f32 * 0.55) as u8,
        )
    } else if p.dark && l < 0.3 {
        p.subtext
    } else {
        c
    }
}

fn status_color(s: &Status, p: &theme::Palette) -> Color32 {
    readable(hex(&s.color).unwrap_or(p.subtext), p)
}

fn status_pill(ui: &mut egui::Ui, s: &Status) {
    if s.name.is_empty() {
        return;
    }
    let p = pal(ui);
    let c = status_color(s, p);
    egui::Frame::new()
        .fill(theme::alpha(c, 0.18))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(s.name.to_uppercase()).small().color(c));
        });
}

/// A painted checkbox; `order` = its number in tick order (shown instead of the check mark).
fn paint_check(
    painter: &egui::Painter,
    c: egui::Pos2,
    on: bool,
    partly: bool,
    order: Option<usize>,
    p: &theme::Palette,
) {
    let r = Rect::from_center_size(c, vec2(15.0, 15.0));
    if on {
        painter.rect_filled(r, 3.5, p.accent);
        match order {
            Some(n) => {
                painter.text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    n.to_string(),
                    egui::FontId::proportional(10.0),
                    p.on_accent,
                );
            }
            None => {
                let s = egui::Stroke::new(1.8, p.on_accent);
                painter.line_segment([pos2(c.x - 4.0, c.y + 0.2), pos2(c.x - 1.2, c.y + 3.0)], s);
                painter.line_segment([pos2(c.x - 1.2, c.y + 3.0), pos2(c.x + 4.2, c.y - 3.2)], s);
            }
        }
    } else {
        painter.rect_stroke(
            r,
            3.5,
            egui::Stroke::new(1.3, p.border_strong),
            egui::StrokeKind::Inside,
        );
        if partly {
            painter.line_segment(
                [pos2(c.x - 3.5, c.y), pos2(c.x + 3.5, c.y)],
                egui::Stroke::new(1.8, p.accent),
            );
        }
    }
}

/// "Dec 12" / "today" / "tomorrow", and whether it's overdue.
fn due_text(ms: i64) -> (String, bool) {
    use chrono::TimeZone;
    let Some(due) = chrono::Local.timestamp_millis_opt(ms).single() else {
        return (String::new(), false);
    };
    let today = chrono::Local::now().date_naive();
    let d = due.date_naive();
    let days = (d - today).num_days();
    let text = match days {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        -1 => "yesterday".to_string(),
        _ => d.format("%b %-d").to_string(),
    };
    (text, days < 0)
}

fn ago_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| crate::hub::ago(&t.to_rfc3339()))
        .unwrap_or_default()
}

/// One row of the list (uniform height): the row's response and its checkbox's.
fn task_row(
    ui: &mut egui::Ui,
    t: &Task,
    order: Option<usize>,
    numbered: bool,
) -> (egui::Response, egui::Response) {
    let p = pal(ui);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), egui::Sense::click());
    let check_rect = Rect::from_min_size(rect.min, vec2(34.0, ROW_H));
    let check = ui.interact(
        check_rect,
        ui.scope_id().with(("cu_check", t.id.as_str())),
        egui::Sense::click(),
    );
    if !ui.is_rect_visible(rect) {
        return (resp, check);
    }
    if order.is_some() {
        ui.painter()
            .rect_filled(rect, 6.0, theme::alpha(p.accent, 0.10));
    }
    if resp.hovered() || check.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    }
    let painter = ui.painter_at(rect);
    let cy = rect.center().y;
    paint_check(
        &painter,
        pos2(rect.left() + 17.0, cy),
        order.is_some(),
        false,
        order.filter(|_| numbered),
        p,
    );
    if t.priority > 0 {
        painter.circle_filled(
            pos2(rect.left() + 40.0, cy),
            3.5,
            priority_color(t.priority, p),
        );
    }
    painter.text(
        pos2(rect.left() + 50.0, cy),
        egui::Align2::LEFT_CENTER,
        t.key(),
        egui::FontId::monospace(11.0),
        p.faint,
    );
    // right side, from the edge inwards: due · status · list
    let small = egui::FontId::proportional(11.5);
    let mut x = rect.right() - 10.0;
    if let Some((due, late)) = t.due.map(due_text) {
        let r = painter.text(
            pos2(x, cy),
            egui::Align2::RIGHT_CENTER,
            &due,
            small.clone(),
            if late { p.red } else { p.subtext },
        );
        x = r.left() - 10.0;
    }
    if !t.status.name.is_empty() {
        let c = status_color(&t.status, p);
        let g = painter.layout_no_wrap(
            t.status.name.to_uppercase(),
            egui::FontId::proportional(10.0),
            c,
        );
        let w = g.size().x + 12.0;
        let pill = Rect::from_min_size(pos2(x - w, cy - 8.0), vec2(w, 16.0));
        painter.rect_filled(pill, 8.0, theme::alpha(c, 0.18));
        painter.galley(pos2(pill.left() + 6.0, cy - g.size().y / 2.0), g, c);
        x = pill.left() - 10.0;
    }
    if !t.list.name.is_empty() {
        let name: String = if t.list.name.chars().count() > 22 {
            format!("{}…", t.list.name.chars().take(21).collect::<String>())
        } else {
            t.list.name.clone()
        };
        let r = painter.text(
            pos2(x, cy),
            egui::Align2::RIGHT_CENTER,
            name,
            small,
            p.faint,
        );
        x = r.left() - 12.0;
    }
    let left = rect.left() + 138.0;
    let g = painter.layout(
        t.name.clone(),
        egui::FontId::proportional(13.5),
        p.text_strong,
        f32::INFINITY,
    );
    painter
        .with_clip_rect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2((x - 4.0).max(left), rect.bottom()),
        ))
        .galley(pos2(left, cy - g.size().y / 2.0), g, p.text_strong);
    let resp = resp.on_hover_text(format!("{} — {}", t.key(), t.name));
    let check = check.on_hover_text(if order.is_some() {
        "Untick"
    } else {
        "Tick it for the agent"
    });
    (resp, check)
}

const HOME_ROW_H: f32 = 28.0;

/// A compact row for Home's Tasks panel: checkbox · key · name · priority · status.
fn home_row(
    ui: &mut egui::Ui,
    t: &Task,
    order: Option<usize>,
    numbered: bool,
) -> (egui::Response, egui::Response) {
    let p = pal(ui);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), HOME_ROW_H), egui::Sense::click());
    let check_rect = Rect::from_min_size(rect.min, vec2(26.0, HOME_ROW_H));
    let check = ui.interact(
        check_rect,
        ui.scope_id().with(("cu_home_check", t.id.as_str())),
        egui::Sense::click(),
    );
    if !ui.is_rect_visible(rect) {
        return (resp, check);
    }
    if resp.hovered() || check.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    }
    let painter = ui.painter_at(rect);
    let cy = rect.center().y;
    paint_check(
        &painter,
        pos2(rect.left() + 12.0, cy),
        order.is_some(),
        false,
        order.filter(|_| numbered),
        p,
    );
    let mut x = rect.right() - 6.0;
    if !t.status.name.is_empty() {
        let r = painter.text(
            pos2(x, cy),
            egui::Align2::RIGHT_CENTER,
            &t.status.name,
            egui::FontId::proportional(11.0),
            status_color(&t.status, p),
        );
        x = r.left() - 8.0;
    }
    if t.priority > 0 && !t.priority_label.is_empty() {
        let c = priority_color(t.priority, p);
        let g = painter.layout_no_wrap(
            t.priority_label.clone(),
            egui::FontId::proportional(10.5),
            c,
        );
        let w = g.size().x + 10.0;
        let pill = Rect::from_min_size(pos2(x - w, cy - 8.0), vec2(w, 16.0));
        painter.rect_filled(pill, 5.0, theme::alpha(c, 0.16));
        painter.galley(pos2(pill.left() + 5.0, cy - g.size().y / 2.0), g, c);
        x = pill.left() - 8.0;
    }
    let left = rect.left() + 28.0;
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{}  ", t.key()),
        0.0,
        egui::TextFormat::simple(egui::FontId::monospace(10.5), p.faint),
    );
    job.append(
        &t.name,
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(13.0), p.text),
    );
    let g = painter.layout_job(job);
    painter
        .with_clip_rect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2((x - 4.0).max(left), rect.bottom()),
        ))
        .galley(pos2(left, cy - g.size().y / 2.0), g, p.text);
    let resp = resp.on_hover_text(format!(
        "{} — {}\nClick to tick · double-click for the details",
        t.key(),
        t.name
    ));
    (resp, check)
}

/// Dev only (`FOXGIT_DEMO=clickup[:detail|start|settings]`): made-up tasks, no network.
#[cfg(debug_assertions)]
pub(super) fn demo(c: &mut ClickUp, arg: &str, repos: &[(PathBuf, String)]) {
    c.demo = true;
    c.cfg.account = Some("Mali".into());
    c.me = Load::Done(User {
        id: 7,
        name: "Mali".into(),
        email: "mali@example.com".into(),
    });
    c.teams = Load::Done(vec![Team {
        id: "9001".into(),
        name: "Shop Inc".into(),
    }]);
    c.spaces.insert(
        "9001".into(),
        Load::Done(vec![
            Space {
                id: "s1".into(),
                name: "Engineering".into(),
            },
            Space {
                id: "s2".into(),
                name: "Marketing".into(),
            },
        ]),
    );
    let st = |name: &str, color: &str, kind: &str, order: i64| Status {
        name: name.into(),
        color: color.into(),
        kind: kind.into(),
        order,
    };
    let statuses = vec![
        st("to do", "#d3d3d3", "open", 0),
        st("in progress", "#4194f6", "custom", 1),
        st("review", "#a875ff", "custom", 2),
        st("complete", "#6bc950", "closed", 3),
    ];
    for l in ["l1", "l2"] {
        c.statuses.insert(l.into(), Load::Done(statuses.clone()));
    }
    let now = chrono::Utc::now().timestamp_millis();
    let day = 86_400_000;
    let mk = |id: &str,
              custom: Option<&str>,
              name: &str,
              status: usize,
              prio: u8,
              due: Option<i64>,
              list: (&str, &str)| Task {
        id: id.into(),
        custom_id: custom.map(String::from),
        name: name.into(),
        status: statuses[status].clone(),
        priority: prio,
        priority_label: ["", "urgent", "high", "normal", "low"][prio as usize].into(),
        assignees: vec!["Mali".into()],
        due,
        updated: Some(now),
        url: task_url(id),
        list: Place {
            id: list.0.into(),
            name: list.1.into(),
        },
        folder: Place {
            id: "f1".into(),
            name: "Shop".into(),
        },
        space: "s1".into(),
        team: "9001".into(),
        parent: None,
    };
    let sprint = ("l1", "Sprint 12");
    let bugs = ("l2", "Bugs");
    let tasks = vec![
        mk(
            "86c1a2b3d",
            Some("SHOP-142"),
            "Checkout fails with an empty cart",
            0,
            1,
            Some(now - day),
            bugs,
        ),
        mk(
            "86c1a2b3e",
            Some("SHOP-139"),
            "Rate limit the public API",
            0,
            2,
            Some(now + 2 * day),
            sprint,
        ),
        mk(
            "86c1a2b3f",
            Some("SHOP-137"),
            "Show order totals in the user's currency",
            1,
            3,
            Some(now + 5 * day),
            sprint,
        ),
        mk(
            "86c1a2b3g",
            Some("SHOP-131"),
            "Dark mode for the admin pages",
            0,
            4,
            None,
            sprint,
        ),
        mk(
            "86c1a2b3h",
            Some("SHOP-127"),
            "Orders export times out for big shops",
            2,
            2,
            Some(now + day),
            bugs,
        ),
        mk(
            "86c1a2b3j",
            None,
            "Flaky test: payments webhook retries",
            0,
            0,
            None,
            bugs,
        ),
    ];
    let q = Query {
        team: "9001".into(),
        assignee: Some(7),
        space: None,
        list: None,
        include_closed: false,
    };
    let first = tasks[0].clone();
    c.details.insert(
        first.id.clone(),
        Load::Done(Detail {
            task: first.clone(),
            markdown: "When the cart is empty, **Checkout** throws instead of showing the empty state.\n\n1. Open the shop\n2. Remove every item\n3. Click Checkout\n\nExpected: \"Your cart is empty\". `src/cart.rs` looks involved.".into(),
            checklists: vec![Checklist {
                id: "cl1".into(),
                name: "Done when".into(),
                items: vec![
                    CheckItem { checklist: "cl1".into(), id: "i1".into(), name: "Reproduce it in a test".into(), resolved: true, depth: 0 },
                    CheckItem { checklist: "cl1".into(), id: "i2".into(), name: "Show the empty-cart message".into(), resolved: false, depth: 0 },
                    CheckItem { checklist: "cl1".into(), id: "i3".into(), name: "Disable the Checkout button".into(), resolved: false, depth: 1 },
                    CheckItem { checklist: "cl1".into(), id: "i4".into(), name: "Update the changelog".into(), resolved: false, depth: 0 },
                ],
            }],
            subtasks: vec![mk("86c1a2b3k", None, "Add an empty-cart illustration", 0, 0, None, bugs)],
            comments: vec![
                Comment { author: "Mali".into(), text: "Taking this one.".into(), date: Some(now - 2 * 3_600_000) },
                Comment { author: "Ann".into(), text: "Seen in production since Friday's release.".into(), date: Some(now - 20 * 3_600_000) },
            ],
        }),
    );
    c.tasks = Some((q, Instant::now(), Load::Done(tasks)));
    c.refresh_known();
    match arg {
        "detail" => c.selected = Some(first.id),
        "start" => {
            c.ticked = vec!["86c1a2b3e".into(), "86c1a2b3d".into(), "86c1a2b3f".into()];
            // Sprint 12 → the first project; Bugs isn't mapped yet: FoxGit asks
            if let Some((path, _)) = repos.first() {
                c.cfg.set_list_repo(ListRepo {
                    list_id: "l1".into(),
                    list: "Sprint 12".into(),
                    space_id: "s1".into(),
                    space: "Engineering".into(),
                    repo: path.clone(),
                });
            }
        }
        "settings" => {
            c.demo_scroll = true;
            if let Some((path, _)) = repos.first() {
                c.cfg.set_list_repo(ListRepo {
                    list_id: "l1".into(),
                    list: "Sprint 12".into(),
                    space_id: "s1".into(),
                    space: "Engineering".into(),
                    repo: path.clone(),
                });
                c.cfg.set_space_repo(SpaceRepo {
                    space_id: "s1".into(),
                    space: "Engineering".into(),
                    repo: path.clone(),
                });
                c.cfg.set_status("l1", "in progress");
            }
        }
        // ticked and ready: both lists have their project
        _ => {
            c.ticked = vec!["86c1a2b3e".into(), "86c1a2b3d".into()];
            if let Some((path, _)) = repos.first() {
                for (id, name) in [("l1", "Sprint 12"), ("l2", "Bugs")] {
                    c.cfg.set_list_repo(ListRepo {
                        list_id: id.into(),
                        list: name.into(),
                        space_id: "s1".into(),
                        space: "Engineering".into(),
                        repo: path.clone(),
                    });
                }
            }
        }
    }
}
