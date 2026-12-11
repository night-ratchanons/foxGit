//! Projects → Inbox → ClickUp: the task list (filters, ClickUp-style List view grouped by
//! status — `listview.rs` —, a checkbox per row), a task's detail (✨ Ask an agent), and the
//! start bar for ticked tasks (agent, model, project — asking which project a List belongs to
//! the first time —, write-back choices, "Do them one by one" / "Start them side by side").

use super::listview::{self, paint_check, GroupBy, Row};
use super::*;
use crate::theme;
use egui::vec2;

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
        // a task's detail is a window over the list (`detail_popup`)
        self.detail_popup(ui.ctx(), repos);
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
        // a task opened from Home shows as a window over it
        self.detail_popup(ui.ctx(), repos);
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
            let row_h = listview::COMPACT_H;
            let h = (row_h + ui.spacing().item_spacing.y) * shown.len().min(rows.max(1)) as f32;
            egui::ScrollArea::vertical()
                .id_salt("clickup_home_list")
                .auto_shrink([false, true])
                .max_height(h)
                .min_scrolled_height(h)
                .show_rows(ui, row_h, shown.len(), |ui, range| {
                    for t in &shown[range] {
                        let order = self.ticked.iter().position(|x| x == &t.id).map(|i| i + 1);
                        let id = ui.scope_id().with(("cu_home_row", t.id.as_str()));
                        let busy = self.in_chat.get(&t.id).cloned();
                        let alert = self.alert_of(&t.id).map(|a| a.kind);
                        let (row, check, chip) =
                            listview::compact_row(ui, t, order, numbered, busy.as_ref(), alert, id);
                        if let (Some(c), Some(b)) = (chip.filter(|r| r.clicked()), &busy) {
                            let _ = c;
                            self.events.push(Event::OpenChat {
                                repo: b.repo.clone(),
                                chat: b.chat,
                            });
                        } else if check.clicked() {
                            if busy.is_none() {
                                toggle = Some(t.id.clone());
                            }
                        } else if row.clicked() {
                            if !self.details.contains_key(&t.id) && !self.demo {
                                self.load_detail(&t.id);
                            }
                            self.seen(&t.id);
                            self.selected = Some(t.id.clone());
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
                        // two Lists with one name (in different folders): say which
                        let twin = lists
                            .iter()
                            .any(|x| x.list.id != t.list.id && x.list.name == t.list.name);
                        let label = if twin {
                            let place = if !t.folder.name.is_empty()
                                && !t.folder.name.eq_ignore_ascii_case("hidden")
                            {
                                t.folder.name.clone()
                            } else {
                                self.space_name(&t.space).unwrap_or_else(|| t.list.id.clone())
                            };
                            format!("{} · {place}", t.list.name)
                        } else {
                            t.list.name.clone()
                        };
                        if ui
                            .small_button(format!("Link “{label}” here"))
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

    /// 🔔 Watch: the Lists FoxLayers keeps an eye on (new / reopened / assigned tasks).
    fn watch_button(&mut self, ui: &mut egui::Ui) {
        // on a project's Tasks page: that project's Lists
        let scope = self.project.clone();
        let n = match &scope {
            Some(pr) => self
                .cfg
                .watch
                .lists
                .iter()
                .filter(|l| {
                    self.watch_project(l)
                        .is_some_and(|r| crate::shell::model::same(r, pr))
                })
                .count(),
            None => self.cfg.watch.lists.len(),
        };
        let label = match n {
            0 => "Watch".to_string(),
            n => format!("Watching {n}"),
        };
        let kind = if n > 0 {
            crate::look::Kind::Link
        } else {
            crate::look::Kind::Secondary
        };
        let r = crate::look::button(ui, "bell", &label, kind, true, true).on_hover_text(match &scope {
            Some(pr) => format!(
                "Watch {}'s Lists: a notification and an orange dot for new tasks, reopened ones and tasks assigned to you",
                super::folder_name(pr)
            ),
            None => "Watch Lists: a notification and an orange dot for new tasks, reopened ones and tasks assigned to you".to_string(),
        });
        egui::Popup::menu(&r)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.watch_menu(ui, scope.as_deref()));
    }

    /// The watched Lists as checkboxes and the options — the 🔔 menu and Settings. `scope` = a
    /// project's Tasks page: only the Lists linked to it; otherwise every List read so far,
    /// grouped by the project it's linked to.
    pub(super) fn watch_menu(&mut self, ui: &mut egui::Ui, scope: Option<&std::path::Path>) {
        let p = pal(ui);
        ui.set_min_width(300.0);
        let title = match scope {
            Some(pr) => format!("Watch {}'s Lists", super::folder_name(pr)),
            None => "Watch Lists".to_string(),
        };
        ui.label(RichText::new(title).strong().color(p.text_strong));
        ui.label(
            RichText::new(format!(
                "Checked every {} minutes while FoxLayers is open: new tasks, reopened ones and tasks assigned to you get a notification (with the project's name) and an orange dot.",
                super::watch::EVERY_SECS / 60
            ))
            .small()
            .color(p.subtext),
        );
        ui.add_space(4.0);
        // every List read so far; watched ones first even when their space isn't read
        struct Row {
            space_id: String,
            space: String,
            id: String,
            name: String,
            repo: Option<PathBuf>,
        }
        let space_names: Vec<(String, String)> =
            match self.team().and_then(|t| self.spaces.get(&t.id)) {
                Some(Load::Done(v)) => v.iter().map(|s| (s.id.clone(), s.name.clone())).collect(),
                _ => Vec::new(),
            };
        let space_name = |id: &str| {
            space_names
                .iter()
                .find(|(s, _)| s == id)
                .map(|(_, n)| n.clone())
                .unwrap_or_default()
        };
        let mut rows: Vec<Row> = Vec::new();
        for l in &self.cfg.watch.lists {
            rows.push(Row {
                space_id: l.space.clone(),
                space: space_name(&l.space),
                id: l.id.clone(),
                name: l.name.clone(),
                repo: self.watch_project(l).cloned(),
            });
        }
        for (sid, sname) in &space_names {
            if let Some(Load::Done(ls)) = self.lists.get(sid) {
                for l in ls {
                    if !rows.iter().any(|r| r.id == l.id) {
                        rows.push(Row {
                            space_id: sid.clone(),
                            space: sname.clone(),
                            id: l.id.clone(),
                            name: l.name.clone(),
                            repo: self.cfg.repo_for(&l.id, sid).cloned(),
                        });
                    }
                }
            }
        }
        let same = |r: &Row, pr: &std::path::Path| {
            r.repo
                .as_deref()
                .is_some_and(|x| crate::shell::model::same(x, pr))
        };
        let elsewhere = match scope {
            Some(pr) => {
                let others = self
                    .cfg
                    .watch
                    .lists
                    .iter()
                    .filter(|l| !rows.iter().any(|r| r.id == l.id && same(r, pr)))
                    .count();
                rows.retain(|r| same(r, pr));
                others
            }
            None => 0,
        };
        // by project (alphabetically), the Lists linked to none last; by space, then name
        rows.sort_by(|a, b| {
            let key = |r: &Row| {
                (
                    r.repo.is_none(),
                    r.repo
                        .as_deref()
                        .map(super::folder_name)
                        .unwrap_or_default(),
                    r.space.clone(),
                )
            };
            key(a).cmp(&key(b))
        });
        if rows.is_empty() {
            ui.label(
                RichText::new(match scope {
                    Some(_) => "No ClickUp List is linked to this project yet — start a task of one (FoxLayers asks which project it's in), or link it in Settings → Integrations → ClickUp.",
                    None => "Pick a space in the filters first — its Lists show up here.",
                })
                .small()
                .color(p.faint),
            );
        }
        let mut change: Vec<(String, String, String, bool)> = Vec::new();
        if scope.is_some() && rows.iter().any(|r| !self.cfg.watch.watches(&r.id)) {
            let all = format!("Watch all {} of them", rows.len());
            if crate::look::button(ui, "bell", &all, crate::look::Kind::Secondary, true, true)
                .clicked()
            {
                for r in &rows {
                    change.push((r.id.clone(), r.name.clone(), r.space_id.clone(), true));
                }
            }
            ui.add_space(2.0);
        }
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                let mut last: Option<(Option<PathBuf>, String)> = None;
                for r in &rows {
                    let group = (r.repo.clone(), r.space.clone());
                    if last.as_ref().map(|l| &l.0) != Some(&r.repo) && scope.is_none() {
                        ui.add_space(4.0);
                        let head = r
                            .repo
                            .as_deref()
                            .map(super::folder_name)
                            .unwrap_or_else(|| "Not linked to a project".into());
                        ui.label(RichText::new(head).strong().color(if r.repo.is_some() {
                            p.text
                        } else {
                            p.subtext
                        }));
                    }
                    if last.as_ref() != Some(&group) && !r.space.is_empty() {
                        ui.label(RichText::new(&r.space).small().color(p.faint));
                    }
                    last = Some(group);
                    let mut on = self.cfg.watch.watches(&r.id);
                    if ui.checkbox(&mut on, &r.name).changed() {
                        change.push((r.id.clone(), r.name.clone(), r.space_id.clone(), on));
                    }
                }
            });
        for (id, name, space, on) in change {
            self.set_watch(&id, &name, &space, on);
        }
        if elsewhere > 0 {
            ui.label(
                RichText::new(format!(
                    "+ {elsewhere} watched List{} of other projects (Home → ClickUp → Watch)",
                    if elsewhere == 1 { "" } else { "s" }
                ))
                .small()
                .color(p.faint),
            );
        }
        ui.separator();
        ui.checkbox(&mut self.cfg.watch.mine_only, "Only tasks assigned to me");
        ui.checkbox(&mut self.cfg.watch.system, "System notifications too")
            .on_hover_text("Off: only the bell and the orange dots");
    }

    fn toggle(&mut self, id: &str) {
        match self.ticked.iter().position(|x| x == id) {
            Some(i) => {
                self.ticked.remove(i);
            }
            // a task an agent already works on can't be handed out twice
            None if self.in_chat.contains_key(id) => {}
            None => {
                self.ticked.push(id.to_string());
                self.seen(id);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let all: Vec<Task> = match &self.tasks {
            Some((_, _, Load::Done(v))) => v.clone(),
            _ => Vec::new(),
        };
        ui.horizontal(|ui| {
          // the filters wrap in what the right side (account · 🔔 · ⟳) leaves them
          let right_w = 290.0f32.min(ui.available_width() * 0.4);
          let left_w = (ui.available_width() - right_w).max(200.0);
          ui.allocate_ui_with_layout(
            vec2(left_w, 0.0),
            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
            |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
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
                                self.filter.folder = None;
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
                        self.filter.folder = None;
                        self.filter.list = None;
                    }
                    for s in &spaces {
                        let on = self.filter.space.as_ref() == Some(&s.id);
                        if ui.selectable_label(on, &s.name).clicked() {
                            self.filter.space = Some(s.id.clone());
                            self.filter.folder = None;
                            self.filter.list = None;
                        }
                    }
                });
            // folder: the picked space's folders (only when it has some)
            let space_lists: Vec<Place> = self
                .filter
                .space
                .as_ref()
                .and_then(|s| self.lists.get(s))
                .and_then(Load::done)
                .cloned()
                .unwrap_or_default();
            let mut folders: Vec<(String, String, usize)> = Vec::new();
            for l in space_lists.iter().filter(|l| !l.folder_id.is_empty()) {
                match folders.iter_mut().find(|f| f.0 == l.folder_id) {
                    Some(f) => f.2 += 1,
                    None => folders.push((l.folder_id.clone(), l.folder.clone(), 1)),
                }
            }
            if !folders.is_empty() {
                let cur = self
                    .filter
                    .folder
                    .as_ref()
                    .and_then(|id| folders.iter().find(|f| &f.0 == id))
                    .map(|f| f.1.clone());
                egui::ComboBox::from_id_salt("cu_folder")
                    .selected_text(match &cur {
                        Some(n) => format!("Folder: {n}"),
                        None => "All folders".into(),
                    })
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.filter.folder.is_none(), "All folders")
                            .clicked()
                        {
                            self.filter.folder = None;
                            self.filter.list = None;
                        }
                        for (id, name, n) in &folders {
                            let on = self.filter.folder.as_ref() == Some(id);
                            if ui
                                .selectable_label(on, name)
                                .on_hover_text(format!("{n} List{}", if *n == 1 { "" } else { "s" }))
                                .clicked()
                            {
                                self.filter.folder = Some(id.clone());
                                self.filter.list = None;
                            }
                        }
                    })
                    .response
                    .on_hover_text("A folder of the space: its Lists only");
            }
            // list: the folder's / space's lists, else those of the loaded tasks
            let in_folder = self.filter.folder.clone();
            let mut lists: Vec<Place> = space_lists
                .iter()
                .filter(|l| in_folder.as_ref().is_none_or(|f| &l.folder_id == f))
                .cloned()
                .collect();
            if lists.is_empty() {
                for t in &all {
                    if !t.list.id.is_empty() && !lists.iter().any(|l| l.id == t.list.id) {
                        lists.push(t.list.clone());
                    }
                }
            }
            // inside a folder its Lists go by their own names
            let shown_name = |l: &Place| {
                if in_folder.is_some() {
                    l.short_name().to_string()
                } else {
                    l.name.clone()
                }
            };
            let list_name = |id: &str| {
                lists
                    .iter()
                    .find(|l| l.id == id)
                    .map(shown_name)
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
                        let mark = if self.cfg.watch.watches(&l.id) {
                            "  · watched"
                        } else {
                            ""
                        };
                        if ui
                            .selectable_label(on, format!("{}{mark}", shown_name(l)))
                            .clicked()
                        {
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
            // 🔔 Watch the List (or the folder's Lists) picked above
            let space = self.filter.space.clone().unwrap_or_default();
            let targets: Vec<Place> = match (&self.filter.list, &self.filter.folder) {
                (Some(id), _) => lists.iter().filter(|l| &l.id == id).cloned().collect(),
                (None, Some(_)) => lists.clone(),
                _ => Vec::new(),
            };
            if !targets.is_empty() {
                let watched = targets
                    .iter()
                    .filter(|l| self.cfg.watch.watches(&l.id))
                    .count();
                let all = watched == targets.len();
                let one = self.filter.list.is_some();
                let label = match (one, all) {
                    (true, true) => "Watching this List".to_string(),
                    (true, false) => "Watch this List".to_string(),
                    (false, true) => "Watching this folder".to_string(),
                    (false, false) => format!("Watch this folder's {} Lists", targets.len()),
                };
                ui.add_space(4.0);
                let kind = if all {
                    crate::look::Kind::Link
                } else {
                    crate::look::Kind::Secondary
                };
                if crate::look::button(ui, "bell", &label, kind, true, true)
                    .on_hover_text(if all {
                        "Watched: new tasks, reopened ones and tasks assigned to you get a notification and an orange dot — click to stop"
                    } else {
                        "A notification and an orange dot for new tasks, reopened ones and tasks assigned to you"
                    })
                    .clicked()
                {
                    for l in &targets {
                        self.set_watch(&l.id, &l.name, &space, !all);
                    }
                }
            }
            },
          );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⟳").on_hover_text("Refresh").clicked() && !self.demo {
                    if let Some(q) = self.query() {
                        self.load_list(q);
                    }
                }
                self.watch_button(ui);
                if let Some(u) = self.me.done() {
                    ui.label(RichText::new(&u.name).small().color(p.faint));
                }
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let visible = self.visible();
            let n_vis = visible.len();
            let free: Vec<&Task> = visible
                .iter()
                .filter(|t| !self.in_chat.contains_key(&t.id))
                .collect();
            let all_on = !free.is_empty() && free.iter().all(|t| self.ticked.contains(&t.id));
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
                        if !self.ticked.contains(&t.id) && !self.in_chat.contains_key(&t.id) {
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
            // what happened in the watched Lists since you last looked
            let project = self.project.clone();
            let n_alerts = self.alert_count(project.as_deref());
            if n_alerts > 0 {
                ui.add_space(6.0);
                let text = if n_alerts == 1 {
                    "1 to look at".to_string()
                } else {
                    format!("{n_alerts} to look at")
                };
                if theme::status_chip(ui, &text, p.orange)
                    .on_hover_text(
                        "New, reopened or newly assigned to you in the Lists you watch — open a task (or click here) to mark it seen",
                    )
                    .clicked()
                {
                    let ids: Vec<String> = self
                        .cfg
                        .watch
                        .alerts
                        .iter()
                        .filter(|a| {
                            project.as_deref().is_none_or(|r| {
                                self.cfg
                                    .repo_for(&a.list_id, &a.space)
                                    .is_some_and(|x| crate::shell::model::same(x, r))
                            })
                        })
                        .map(|a| a.task.clone())
                        .collect();
                    for id in ids {
                        self.seen(&id);
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let narrow = ui.available_width() < 420.0;
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter.search)
                        .hint_text("🔍  Filter tasks")
                        .desired_width(if narrow { 150.0 } else { 220.0 }),
                );
                let by = self.group_by();
                egui::ComboBox::from_id_salt("cu_group_by")
                    .selected_text(by.label())
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for g in GroupBy::ALL {
                            if ui.selectable_label(g == by, g.label()).clicked() {
                                self.cfg.group_by = g.key().to_string();
                            }
                        }
                    })
                    .response
                    .on_hover_text("Group the tasks like ClickUp's List view");
                ui.label(RichText::new("Group by").color(p.subtext));
            });
        });
    }

    pub(super) fn group_by(&self) -> GroupBy {
        GroupBy::from_key(&self.cfg.group_by)
    }

    /// Folding is remembered per List shown (all Lists = "*"), grouping and group.
    fn fold_key(&self, by: GroupBy, g: &listview::Group) -> String {
        let scope = self.filter.list.as_deref().unwrap_or("*");
        format!("{scope}|{}|{}", by.key(), g.key)
    }

    fn folded(&self, by: GroupBy, g: &listview::Group) -> bool {
        self.folds
            .get(&self.fold_key(by, g))
            .copied()
            .unwrap_or(g.finished)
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
        let by = self.group_by();
        let me = self.me.done().map(|u| u.name.clone());
        let groups = listview::group_tasks(shown, by, me.as_deref());
        let rows = listview::flatten(&groups, by != GroupBy::None, |g| self.folded(by, g));
        let subtasks = listview::subtask_counts(shown);
        // the List column only says something when the tasks are in several Lists
        let one_list = self.filter.list.is_some()
            || by == GroupBy::List
            || shown.iter().all(|t| t.list.id == shown[0].list.id);
        let char_w = ui
            .painter()
            .layout_no_wrap("0".into(), egui::FontId::monospace(11.0), p.faint)
            .size()
            .x;
        let key_chars = shown
            .iter()
            .map(|t| t.key().chars().count())
            .max()
            .unwrap_or(0);
        let key_w = (key_chars as f32 * char_w).clamp(char_w * 4.0, 96.0);
        let cols = listview::columns(ui.available_width(), listview::lead(key_w), !one_list);
        listview::column_header(ui, &cols);
        let numbered = self.ticked.len() > 1;
        let mut toggle: Option<String> = None;
        let mut open: Option<String> = None;
        let mut fold: Option<usize> = None;
        let mut tick_group: Option<usize> = None;
        let row_h = listview::ROW_H;
        let max_h = (ui.available_height() - bar_h).max(row_h * 3.0);
        ui.scope(|ui| {
            // rows touch: ClickUp's thin lines between them, no gaps
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("clickup_list")
                .auto_shrink([false, true])
                .max_height(max_h)
                .show_rows(ui, row_h, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        match *row {
                            Row::Header(gi) => {
                                let g = &groups[gi];
                                let on = g
                                    .rows
                                    .iter()
                                    .filter(|(i, _)| self.ticked.contains(&shown[*i].id))
                                    .count();
                                let id = ui.scope_id().with(("cu_group", by.key(), &g.key));
                                let (head, check) = listview::header_row(
                                    ui,
                                    g,
                                    self.folded(by, g),
                                    on > 0 && on == g.count(),
                                    on > 0,
                                    id,
                                );
                                if check.clicked() {
                                    tick_group = Some(gi);
                                } else if head.clicked() {
                                    fold = Some(gi);
                                }
                            }
                            Row::Task { group, task, depth } => {
                                let (g, t) = (&groups[group], &shown[task]);
                                let order =
                                    self.ticked.iter().position(|x| x == &t.id).map(|i| i + 1);
                                let busy = self.in_chat.get(&t.id).cloned();
                                let look = listview::RowLook {
                                    cols,
                                    key_w,
                                    prefix: g.prefix.as_deref(),
                                    subtasks: subtasks.get(&t.id).copied().unwrap_or(0),
                                    order,
                                    numbered,
                                    depth,
                                    busy: busy.as_ref(),
                                    alert: self.alert_of(&t.id).map(|a| a.kind),
                                };
                                let id = ui.scope_id().with(("cu_task", &g.key, t.id.as_str()));
                                let (row, check, chip) = listview::task_row(ui, t, &look, id);
                                if chip.is_some_and(|r| r.clicked()) {
                                    if let Some(b) = &busy {
                                        self.events.push(Event::OpenChat {
                                            repo: b.repo.clone(),
                                            chat: b.chat,
                                        });
                                    }
                                } else if check.clicked() {
                                    if busy.is_none() {
                                        toggle = Some(t.id.clone());
                                    }
                                } else if row.clicked() {
                                    open = Some(t.id.clone());
                                }
                            }
                        }
                    }
                });
        });
        if let Some(gi) = fold {
            let g = &groups[gi];
            let now = self.folded(by, g);
            let key = self.fold_key(by, g);
            self.folds.insert(key, !now);
        }
        if let Some(gi) = tick_group {
            let ids: Vec<String> = groups[gi]
                .rows
                .iter()
                .map(|(i, _)| shown[*i].id.clone())
                .filter(|id| !self.in_chat.contains_key(id))
                .collect();
            if ids.iter().all(|id| self.ticked.contains(id)) {
                self.ticked.retain(|id| !ids.contains(id));
            } else {
                for id in ids {
                    if !self.ticked.contains(&id) {
                        self.ticked.push(id);
                    }
                }
            }
        }
        if let Some(id) = toggle {
            self.toggle(&id);
        }
        if let Some(id) = open {
            if !self.details.contains_key(&id) && !self.demo {
                self.load_detail(&id);
            }
            self.seen(&id);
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
        // the projects the ticked tasks go to, in order
        let mut used: Vec<PathBuf> = Vec::new();
        for (_, r) in &mapped {
            if !used.contains(r) {
                used.push(r.clone());
            }
        }
        // whose choices the bar shows and changes: those projects, else the project whose Tasks
        // page this is (none = the defaults)
        let keys: Vec<PathBuf> = if used.is_empty() {
            self.project.iter().cloned().collect()
        } else {
            used.clone()
        };
        let remembered = if keys.is_empty() {
            "Remembered until FoxLayers quits".to_string()
        } else {
            format!(
                "Remembered for {}",
                keys.iter().map(&repo_name).collect::<Vec<_>>().join(", ")
            )
        };
        let mut w = self.bar_write(&keys);
        let mut start: Option<bool> = None;
        let mut add: Option<u64> = None;
        let mut chosen: Option<(AgentKind, String)> = None;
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
                    let (saved_kind, saved_model) = self.bar_agent(&keys);
                    let kind = saved_kind
                        .filter(|k| installed.contains(k))
                        .or_else(|| installed.contains(&agents.last_kind).then_some(agents.last_kind))
                        .or_else(|| installed.first().copied());
                    let last_model = |k: AgentKind| {
                        agents
                            .last_models
                            .iter()
                            .rev()
                            .find(|(x, _)| *x == k)
                            .map(|(_, m)| m.clone())
                            .unwrap_or_default()
                    };
                    match kind {
                        None => {
                            ui.label(
                                RichText::new("No agent CLI is installed — see the Agents view")
                                    .color(p.yellow),
                            );
                        }
                        Some(kind) => {
                            ui.label(RichText::new("Agent").color(p.subtext));
                            let mut picked: Option<AgentKind> = None;
                            egui::ComboBox::from_id_salt("cu_agent")
                                .selected_text(kind.name())
                                .width(120.0)
                                .show_ui(ui, |ui| {
                                    for k in &installed {
                                        if ui.selectable_label(*k == kind, k.name()).clicked() {
                                            picked = Some(*k);
                                        }
                                    }
                                })
                                .response
                                .on_hover_text(&remembered);
                            let models = crate::prompts::models(kind);
                            // the remembered model goes with the remembered agent
                            let mut model_text = match (saved_kind, &saved_model) {
                                (Some(k), Some(m)) if k == kind => m.clone(),
                                _ => last_model(kind),
                            };
                            let before = model_text.clone();
                            let model = &mut model_text;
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
                                })
                                .response
                                .on_hover_text(&remembered);
                            chosen = Some(match picked {
                                Some(k) => {
                                    let m = last_model(k);
                                    self.set_bar_agent(&keys, k, m.clone());
                                    (k, m)
                                }
                                None => {
                                    if model_text != before {
                                        self.set_bar_agent(&keys, kind, model_text.clone());
                                    }
                                    (kind, model_text)
                                }
                            });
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
                                RichText::new("FoxLayers remembers it — change it in Settings → Integrations → ClickUp.")
                                    .small()
                                    .color(p.faint),
                            );
                        });
                }
                ui.add_space(4.0);
                // what happens when it starts / when it's done (remembered per project)
                for r in &used {
                    self.want_branches(r);
                }
                let several = used.len() > 1;
                // the row names in one column, so "When it's done:"'s second line lines up
                let head_w = ["When it starts:", "When it's done:", "Then:"]
                    .iter()
                    .map(|t| {
                        ui.painter()
                            .layout_no_wrap(t.to_string(), egui::FontId::proportional(13.5), p.text)
                            .size()
                            .x
                    })
                    .fold(0.0, f32::max)
                    + 8.0;
                let head = |ui: &mut egui::Ui, text: &str| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(head_w, 22.0), egui::Sense::hover());
                    if !text.is_empty() {
                        ui.painter().text(
                            rect.left_center(),
                            egui::Align2::LEFT_CENTER,
                            text,
                            egui::FontId::proportional(13.5),
                            p.text_strong,
                        );
                    }
                };
                ui.horizontal_wrapped(|ui| {
                    head(ui, "When it starts:");
                    if !used.is_empty() {
                        let direct = used.iter().all(|r| self.cfg.prefs(r).direct);
                        let mut pick = direct;
                        let labels = ["New branch from", "Work right on"];
                        egui::ComboBox::from_id_salt("cu_work_on")
                            .selected_text(labels[usize::from(direct)])
                            .width(combo_w(ui, labels[usize::from(direct)]))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut pick, false, labels[0]).on_hover_text(
                                    "The agent works on a new branch (cu/…) made from the branch you pick; you merge it, or Then: does",
                                );
                                ui.selectable_value(&mut pick, true, labels[1]).on_hover_text(
                                    "The agent still works in its own copy, but when it's done its commits go right onto the branch you pick — as if made there (no cu/… branch to merge)",
                                );
                            })
                            .response
                            .on_hover_text("Where the agent's commits end up (remembered for this project)");
                        if pick != direct {
                            for r in &used {
                                let mut x = self.cfg.prefs(r);
                                x.direct = pick;
                                self.cfg.set_prefs(x);
                            }
                        }
                    }
                    for r in &used {
                        let prefix = several.then(|| repo_name(r));
                        self.branch_picker(ui, r, Pick::Start, prefix);
                    }
                    if !used.is_empty() {
                        ui.add_space(6.0);
                    }
                    if ui
                        .checkbox(&mut w.move_status, "Move to")
                        .on_hover_text(format!(
                            "Set the task's status when its agent starts on it · {remembered}"
                        ))
                        .changed()
                    {
                        self.set_write(&keys, Write::Move, w.move_status);
                    }
                    ui.add_enabled_ui(w.move_status, |ui| {
                        self.status_picker(ui, ticked, false)
                    });
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    head(ui, "When it's done:");
                    if ui
                        .checkbox(&mut w.tick, "Tick finished checklist items")
                        .on_hover_text(format!(
                            "The agent lists the checklist items it finished; FoxLayers ticks those (exact matches only) · {remembered}"
                        ))
                        .changed()
                    {
                        self.set_write(&keys, Write::Tick, w.tick);
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("Move to").color(p.text))
                        .on_hover_text("The task's status when it's done — with a pull request, once the pull request is open. Never moves a task backwards; a failed or stopped turn never moves it.");
                    self.status_picker(ui, ticked, true);
                    ui.add_space(6.0);
                    if ui
                        .checkbox(&mut w.comment, "Comment")
                        .on_hover_text(format!(
                            "A short comment when it's done (agent, branch, files changed) — with a pull request, its link once it's open · {remembered}"
                        ))
                        .changed()
                    {
                        self.set_write(&keys, Write::Comment, w.comment);
                    }
                });
                if !used.is_empty() {
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        head(ui, "Then:");
                        let prefs: Vec<ProjectPrefs> =
                            used.iter().map(|r| self.cfg.prefs(r)).collect();
                        let then = if prefs.iter().all(|x| x.pr) {
                            Then::Pr
                        } else if prefs.iter().all(|x| x.merge && !x.pr) {
                            Then::Merge
                        } else {
                            Then::Leave
                        };
                        let direct = prefs.iter().all(|x| x.direct);
                        let one_by_one = ticked.len() > 1;
                        let mut pick = then;
                        egui::ComboBox::from_id_salt("cu_then")
                            .selected_text(then.label())
                            .width(combo_w(ui, then.label()))
                            .show_ui(ui, |ui| {
                                for t in [Then::Leave, Then::Merge, Then::Pr] {
                                    ui.selectable_value(&mut pick, t, t.label())
                                        .on_hover_text(t.help(one_by_one));
                                }
                            })
                            .response
                            .on_hover_text("What happens once the agent is done (remembered for this project)");
                        if pick != then {
                            for r in &used {
                                let mut x = self.cfg.prefs(r);
                                x.pr = pick == Then::Pr;
                                x.merge = pick == Then::Merge;
                                self.cfg.set_prefs(x);
                            }
                        }
                        match pick {
                            Then::Leave => {
                                let starts: Vec<String> = used
                                    .iter()
                                    .map(|r| self.local_name(r, &self.shown_branches(r).0))
                                    .collect();
                                let note = if direct {
                                    format!(
                                        "its commits go onto {} — nothing is pushed",
                                        starts.join(", ")
                                    )
                                } else {
                                    "it stays on its cu/… branch — Review & merge it from the chat".into()
                                };
                                ui.label(RichText::new(note).small().color(p.faint));
                            }
                            Then::Merge => {
                                for r in &used {
                                    let prefix = several.then(|| repo_name(r));
                                    self.branch_picker(ui, r, Pick::Merge, prefix);
                                }
                                let mut push = prefs.iter().all(|x| x.merge_push);
                                if ui
                                    .checkbox(&mut push, "Push")
                                    .on_hover_text("Push the branch after the merge (it's brought up to date with its remote first)")
                                    .changed()
                                {
                                    for r in &used {
                                        let mut x = self.cfg.prefs(r);
                                        x.merge_push = push;
                                        self.cfg.set_prefs(x);
                                    }
                                }
                            }
                            Then::Pr => {
                                for r in &used {
                                    let prefix = several.then(|| repo_name(r));
                                    self.branch_picker(ui, r, Pick::Pr, prefix);
                                }
                                let mut draft = prefs.iter().all(|x| x.draft);
                                if ui
                                    .checkbox(&mut draft, "Draft")
                                    .on_hover_text("Off: the pull request is ready for review (for testers)")
                                    .changed()
                                {
                                    for r in &used {
                                        let mut x = self.cfg.prefs(r);
                                        x.draft = draft;
                                        self.cfg.set_prefs(x);
                                    }
                                }
                                let same = used.iter().any(|r| {
                                    let (start, base, _) = self.shown_branches(r);
                                    self.cfg.prefs(r).direct && self.local_name(r, &start) == base
                                });
                                if same {
                                    ui.label(
                                        RichText::new("pick another branch for the pull request than the one it works on")
                                            .small()
                                            .color(p.orange),
                                    );
                                }
                            }
                        }
                    });
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    // the shown project's last chat can take them as its next steps
                    if let Some((chat, title, repo)) = self.chat_target.clone() {
                        let all_there =
                            !mapped.is_empty() && mapped.iter().all(|(_, r)| *r == repo);
                        if all_there
                            && ui
                                .add_enabled(
                                    self.preparing.is_none(),
                                    egui::Button::new(format!(
                                        "＋  Add to “{}”",
                                        crate::agents::first_line(&title, 28)
                                    ))
                                    .min_size(vec2(0.0, 28.0)),
                                )
                                .on_hover_text("Send them to that chat as its next steps — one by one, once it's free")
                                .clicked()
                        {
                            add = Some(chat);
                        }
                    }
                    let ready = unmapped.is_none() && chosen.is_some() && self.preparing.is_none();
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
        if let Some(chat) = add {
            self.add_ticked(chat, mapped);
        } else if let (Some(one_by_one), Some((kind, model))) = (start, chosen) {
            self.start(one_by_one, kind, model, mapped);
        }
    }

    /// "Move to [status ▾]" per list of the ticked tasks (remembered per list): the status when
    /// the agent starts (`done` = false: an in-progress-like one, never a finished one), or when
    /// it's done (`done`: a "ready / test / review"-like one by default, any status).
    fn status_picker(&mut self, ui: &mut egui::Ui, ticked: &[Task], done: bool) {
        let mut lists: Vec<Place> = Vec::new();
        for t in ticked {
            if !lists.iter().any(|l| l.id == t.list.id) {
                lists.push(t.list.clone());
            }
        }
        let label_for = |me: &Self, list: &str| -> String {
            let saved = if done {
                me.cfg.done_status_for(list)
            } else {
                me.cfg.status_for(list)
            };
            match saved {
                Some("") => "don't move".into(),
                Some(s) => s.to_string(),
                None => match me.statuses.get(list) {
                    Some(Load::Done(v)) => if done {
                        work::choose_done(v)
                    } else {
                        work::choose_progress(v)
                    }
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
        ui.push_id(("cu_status_picker", done), |ui| {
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
                            for s in v.iter().filter(|s| done || !s.finished()) {
                                if ui
                                    .selectable_label(cur.eq_ignore_ascii_case(&s.name), &s.name)
                                    .clicked()
                                {
                                    if done {
                                        self.cfg.set_done_status(&l.id, &s.name);
                                    } else {
                                        self.cfg.set_status(&l.id, &s.name);
                                    }
                                }
                            }
                            if ui
                                .selectable_label(cur == "don't move", "Don't move")
                                .clicked()
                            {
                                if done {
                                    self.cfg.set_done_status(&l.id, "");
                                } else {
                                    self.cfg.set_status(&l.id, "");
                                }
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
        });
    }

    /// "[develop ▾]": the branch chats start from (or work right on), the one the pull request
    /// goes into or the one the work is merged into, for one project (remembered per project;
    /// `prefix` = its name when several are ticked).
    fn branch_picker(
        &mut self,
        ui: &mut egui::Ui,
        repo: &std::path::Path,
        which: Pick,
        prefix: Option<String>,
    ) {
        let p = pal(ui);
        let (start, base, into) = self.shown_branches(repo);
        let pr = which != Pick::Start;
        let current = match which {
            Pick::Start => start,
            Pick::Pr => base,
            Pick::Merge => into,
        };
        let loaded = self.branches.get(repo).and_then(|(_, l)| l.done()).cloned();
        let choices: Vec<String> = match &loaded {
            Some(b) if pr => b.pr_choices(),
            Some(b) => b.start_choices(),
            None => Vec::new(),
        };
        if let Some(name) = prefix {
            ui.label(RichText::new(format!("{name}:")).color(p.subtext));
        }
        let text = match (current.is_empty(), &loaded) {
            (false, _) => current.clone(),
            (true, None) if matches!(self.branches.get(repo), Some((_, Load::Busy))) => "…".into(),
            (true, _) if pr => "the chat's branch".into(),
            (true, _) => "current branch".into(),
        };
        let salt = ("cu_branch", which, repo.display().to_string());
        let mut picked: Option<String> = None;
        egui::ComboBox::from_id_salt(salt)
            .selected_text(text)
            .width(104.0)
            .height(320.0)
            .show_ui(ui, |ui| {
                if choices.is_empty() {
                    ui.label(
                        RichText::new("Reading the branches…")
                            .small()
                            .color(p.faint),
                    );
                }
                for c in &choices {
                    if ui.selectable_label(*c == current, c).clicked() {
                        picked = Some(c.clone());
                    }
                }
            })
            .response
            .on_hover_text(match which {
                Pick::Start => "The branch the agent's copy starts from (remembered for this project)",
                Pick::Pr => "The branch the pull request goes into (remembered for this project)",
                Pick::Merge => "The branch the work is merged into when it's done (remembered for this project)",
            });
        if let Some(c) = picked {
            let mut x = self.cfg.prefs(repo);
            match which {
                Pick::Start => x.start = c,
                Pick::Pr => x.pr_base = c,
                Pick::Merge => x.merge_into = c,
            }
            self.cfg.set_prefs(x);
        }
    }

    /// The open task (`selected`) as a window over the page: the list stays where it was. Esc,
    /// a click beside it or × closes it; a subtask opens in the same window.
    pub(super) fn detail_popup(&mut self, ctx: &egui::Context, repos: &[(PathBuf, String)]) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let screen = ctx.content_rect();
        let w = (screen.width() - 140.0).clamp(380.0, 880.0);
        let h = (screen.height() - 120.0).max(260.0);
        let r = egui::Modal::new(egui::Id::unique("clickup_task_popup")).show(ctx, |ui| {
            ui.set_width(w);
            // An Area lays its content out in last frame's size, so a window opened while the
            // task was still loading (one line) would keep a 64 pt scroll area for good: up to
            // `h`, as tall as its content, whatever it was before.
            egui::ScrollArea::vertical()
                .id_salt("clickup_task_popup_scroll")
                .max_height(h)
                .min_scrolled_height(h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add_space(2.0);
                    self.detail_ui(ui, &id, repos);
                    ui.add_space(4.0);
                });
        });
        // Esc or a click on the backdrop (popups inside it — pickers — close first)
        if r.should_close() && !egui::Popup::is_any_open(ctx) {
            self.selected = None;
        }
    }

    fn detail_ui(&mut self, ui: &mut egui::Ui, id: &str, repos: &[(PathBuf, String)]) {
        let p = pal(ui);
        // Space › Folder › List · Open in ClickUp ↗ · ×
        let loaded = self
            .details
            .get(id)
            .and_then(Load::done)
            .map(|d| d.task.clone());
        let mut back = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::look::button(ui, "x", "", crate::look::Kind::Secondary, true, true)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    back = true;
                }
                let Some(t) = &loaded else {
                    return;
                };
                if ui
                    .button("Open in ClickUp ↗")
                    .on_hover_text("The task in ClickUp, in your browser")
                    .clicked()
                {
                    let url = if t.url.is_empty() {
                        task_url(&t.id)
                    } else {
                        t.url.clone()
                    };
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let mut crumbs: Vec<String> = Vec::new();
                    if let Some(s) = self.space_name(&t.space) {
                        crumbs.push(s);
                    }
                    if !t.folder.name.is_empty() && !t.folder.name.eq_ignore_ascii_case("hidden") {
                        crumbs.push(t.folder.name.clone());
                    }
                    if !t.list.name.is_empty() {
                        crumbs.push(t.list.name.clone());
                    }
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(RichText::new(crumbs.join("  ›  ")).color(p.subtext))
                            .truncate(),
                    );
                });
            });
        });
        if back {
            self.selected = None;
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
        ui.horizontal(|ui| {
            listview::ui_status_icon(ui, &t.status);
            ui.label(RichText::new(t.key()).monospace().color(p.faint));
            if let Some(parent) = &t.parent {
                ui.label(
                    RichText::new(format!("· subtask of #{parent}"))
                        .small()
                        .color(p.faint),
                );
            }
        });
        ui.add(
            egui::Label::new(
                RichText::new(&t.name)
                    .size(20.0)
                    .strong()
                    .color(p.text_strong),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        // the task's fields, like ClickUp's task page
        let wide = ui.available_width() > 720.0;
        egui::Grid::new(("cu_detail_fields", id))
            .num_columns(if wide { 4 } else { 2 })
            .spacing([16.0, 8.0])
            .min_col_width(70.0)
            .show(ui, |ui| {
                let label = |ui: &mut egui::Ui, s: &str| {
                    ui.label(RichText::new(s).color(p.faint));
                };
                label(ui, "Status");
                ui.horizontal(|ui| listview::ui_status(ui, &t.status));
                if !wide {
                    ui.end_row();
                }
                label(ui, "Assignees");
                ui.horizontal(|ui| listview::ui_people(ui, &t.assignees));
                ui.end_row();
                label(ui, "Due date");
                ui.horizontal(|ui| match t.due.and_then(listview::due_of) {
                    Some((text, due)) => {
                        let open = !t.status.finished();
                        let c = match due {
                            listview::Due::Overdue if open => p.red,
                            listview::Due::Today if open => p.orange,
                            _ => p.text,
                        };
                        let full = t
                            .due
                            .and_then(chrono::DateTime::from_timestamp_millis)
                            .map(|d| {
                                d.with_timezone(&chrono::Local)
                                    .format("%a %-d %b %Y")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        ui.label(RichText::new(text).color(c)).on_hover_text(full);
                    }
                    None => {
                        ui.label(RichText::new("No date").color(p.faint));
                    }
                });
                if !wide {
                    ui.end_row();
                }
                label(ui, "Priority");
                ui.horizontal(|ui| listview::ui_priority(ui, t.priority));
                ui.end_row();
                if !t.tags.is_empty() {
                    label(ui, "Tags");
                    ui.horizontal_wrapped(|ui| listview::ui_tags(ui, &t.tags));
                    ui.end_row();
                }
            });
        ui.add_space(10.0);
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
        // already in a chat: say so, and open that chat instead of starting another
        let busy = self.in_chat_of(&t.id).cloned();
        if let Some(b) = &busy {
            let c = listview::chat_color(b.state, p);
            egui::Frame::new()
                .fill(theme::alpha(c, 0.10))
                .stroke(egui::Stroke::new(1.0, theme::alpha(c, 0.35)))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::weighted_job(
                            &format!("● {}", b.state.label()),
                            13.0,
                            theme::SEMIBOLD,
                            c,
                        ));
                        ui.label(
                            RichText::new(format!(
                                "— an agent has this task in the chat “{}”",
                                b.title
                            ))
                            .color(p.text),
                        );
                        if ui
                            .button("Open the chat")
                            .on_hover_text("Go to the chat working on this task")
                            .clicked()
                        {
                            self.events.push(Event::OpenChat {
                                repo: b.repo.clone(),
                                chat: b.chat,
                            });
                        }
                    });
                });
            ui.add_space(8.0);
        }
        ui.horizontal_wrapped(|ui| {
            let ask = ui.add_enabled(
                self.repo.is_some() && busy.is_none(),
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
                .on_disabled_hover_text(if busy.is_some() {
                    "An agent already has this task — open its chat above"
                } else {
                    "Open the project first"
                })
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
                    // this project's write-back choices; the New chat dialog has its own Auto
                    // PR, so the done status moves after a good turn
                    let opts = work::WriteOpts {
                        pr: false,
                        ..self.cfg.write_opts(&repo)
                    };
                    let start_to = target.as_deref().filter(|_| opts.move_status);
                    let done = work::done_target(
                        &t.status,
                        start_to,
                        &statuses,
                        self.cfg.done_status_for(&t.list.id),
                    );
                    let prep = work::prepare(&d, target.as_deref(), done.as_deref(), opts);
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
                .add_enabled(
                    busy.is_none(),
                    egui::Button::selectable(on, if on { "✔ Ticked" } else { "Tick" }),
                )
                .on_hover_text("Tick it to start it with other tasks (one by one / side by side)")
                .on_disabled_hover_text("An agent already has this task")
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
        let mut open_sub: Option<Task> = None;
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
                    ui.add_space(14.0);
                    let done = c.items.iter().filter(|i| i.resolved).count();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&c.name).strong().color(p.text_strong));
                        ui.label(
                            RichText::new(format!("{done}/{}", c.items.len())).color(p.subtext),
                        );
                        listview::ui_progress(ui, done, c.items.len(), 120.0);
                    });
                    ui.add_space(2.0);
                    for it in &c.items {
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.0);
                            ui.add_space(4.0 + it.depth as f32 * 20.0);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                            paint_check(ui.painter(), rect.center(), it.resolved, false, None, p);
                            let text = RichText::new(&it.name);
                            ui.label(if it.resolved {
                                text.color(p.faint).strikethrough()
                            } else {
                                text.color(p.text)
                            });
                        });
                    }
                }
                if !d.subtasks.is_empty() {
                    ui.add_space(14.0);
                    let closed = d.subtasks.iter().filter(|s| s.status.finished()).count();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Subtasks").strong().color(p.text_strong));
                        ui.label(
                            RichText::new(format!("{closed}/{}", d.subtasks.len()))
                                .color(p.subtext),
                        );
                        listview::ui_progress(ui, closed, d.subtasks.len(), 120.0);
                    });
                    ui.add_space(2.0);
                    for s in &d.subtasks {
                        let bg = ui.painter().add(egui::Shape::Noop);
                        let inner = ui.horizontal(|ui| {
                            ui.set_min_height(30.0);
                            ui.add_space(4.0);
                            listview::ui_status_icon(ui, &s.status);
                            ui.label(RichText::new(s.key()).monospace().size(11.0).color(p.faint));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_space(6.0);
                                    if let Some((text, due)) = s.due.and_then(listview::due_of) {
                                        let c = match due {
                                            listview::Due::Overdue if !s.status.finished() => p.red,
                                            _ => p.subtext,
                                        };
                                        ui.label(RichText::new(text).small().color(c));
                                    }
                                    listview::ui_status(ui, &s.status);
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&s.name).color(p.text),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                        let rect = inner.response.rect;
                        let r = ui.interact(
                            rect,
                            ui.scope_id().with(("cu_subtask", s.id.as_str())),
                            egui::Sense::click(),
                        );
                        if r.hovered() {
                            ui.painter()
                                .set(bg, egui::epaint::RectShape::filled(rect, 6.0, p.hover));
                        }
                        if r.on_hover_text("Open the subtask").clicked() {
                            open_sub = Some(s.clone());
                        }
                    }
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new(format!("Comments ({})", d.comments.len()))
                        .strong()
                        .color(p.text_strong),
                );
                if d.comments.is_empty() {
                    ui.label(RichText::new("No comments yet.").color(p.faint));
                }
                for c in d.comments.iter().take(10) {
                    ui.add_space(8.0);
                    ui.horizontal_top(|ui| {
                        listview::ui_avatar(ui, &c.author, &c.initials, &c.color, 13.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&c.author).strong().color(p.text_strong));
                                if let Some(ms) = c.date {
                                    ui.label(RichText::new(ago_ms(ms)).small().color(p.faint));
                                }
                            });
                            egui::Frame::new()
                                .fill(p.surface0)
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(&c.text).color(p.text))
                                            .wrap(),
                                    );
                                });
                        });
                    });
                }
            });
        if let Some(s) = open_sub {
            if !self.details.contains_key(&s.id) {
                if self.demo {
                    // demos read nothing: the subtask as the list knows it
                    let d = Detail {
                        task: s.clone(),
                        ..Default::default()
                    };
                    self.details.insert(s.id.clone(), Load::Done(d));
                } else {
                    self.load_detail(&s.id);
                }
            }
            self.selected = Some(s.id);
        }
    }
}

fn ago_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| crate::hub::ago(&t.to_rfc3339()))
        .unwrap_or_default()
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
    // Engineering's Lists: two in the "Shop" folder, one without a folder
    let list = |id: &str, name: &str, folder: &str| Place {
        id: id.into(),
        name: if folder.is_empty() {
            name.into()
        } else {
            format!("{folder} / {name}")
        },
        folder_id: if folder.is_empty() {
            String::new()
        } else {
            "f1".into()
        },
        folder: folder.into(),
    };
    c.lists.insert(
        "s1".into(),
        Load::Done(vec![
            list("l1", "Sprint 12", "Shop"),
            list("l2", "Bugs", "Shop"),
            list("l3", "Roadmap", ""),
        ]),
    );
    if arg == "folders" {
        c.filter.space = Some("s1".into());
        c.filter.folder = Some("f1".into());
        c.filter.list = Some("l1".into());
    }
    let st = |name: &str, color: &str, kind: &str, order: i64| Status {
        name: name.into(),
        color: color.into(),
        kind: kind.into(),
        order,
    };
    let statuses = vec![
        st("to do", "#87909e", "open", 0),
        st("in progress", "#4194f6", "custom", 1),
        st("review", "#a875ff", "custom", 2),
        st("ready to test", "#f8ae00", "custom", 3),
        st("complete", "#6bc950", "closed", 4),
    ];
    for l in ["l1", "l2"] {
        c.statuses.insert(l.into(), Load::Done(statuses.clone()));
    }
    let person = |id: u64, name: &str, initials: &str, color: &str| Assignee {
        id,
        name: name.into(),
        initials: initials.into(),
        color: color.into(),
    };
    let mali = person(7, "Mali", "M", "#7b68ee");
    let ann = person(8, "Ann Lee", "AL", "#e8384f");
    // no initials / colour from ClickUp: both come from the name
    let krit = person(9, "Krit", "", "");
    let nok = person(10, "Nok Chai", "NC", "#0f9d9f");
    let tag = |name: &str, color: &str| Tag {
        name: name.into(),
        fg: color.into(),
        bg: color.into(),
    };
    let (bug, backend, frontend) = (
        tag("bug", "#e8384f"),
        tag("backend", "#4466ff"),
        tag("frontend", "#9b59b6"),
    );
    let (ui_tag, perf, ux) = (
        tag("ui", "#f9d900"),
        tag("performance", "#2ecd6f"),
        tag("ux", "#ff7fab"),
    );
    let now = chrono::Utc::now().timestamp_millis();
    let day = 86_400_000;
    let sprint = ("l1", "Sprint 12");
    let bugs = ("l2", "Bugs");
    let mk = |id: &str,
              custom: Option<&str>,
              name: &str,
              status: usize,
              prio: u8,
              due: Option<i64>,
              list: (&str, &str),
              people: &[&Assignee],
              tags: &[&Tag]| Task {
        id: id.into(),
        custom_id: custom.map(String::from),
        name: name.into(),
        status: statuses[status].clone(),
        priority: prio,
        priority_label: ["", "urgent", "high", "normal", "low"][prio as usize].into(),
        assignees: people.iter().map(|a| (*a).clone()).collect(),
        tags: tags.iter().map(|t| (*t).clone()).collect(),
        due,
        updated: Some(now),
        created: Some(now),
        url: task_url(id),
        list: Place {
            id: list.0.into(),
            name: list.1.into(),
            ..Default::default()
        },
        folder: Place {
            id: "f1".into(),
            name: "Shop".into(),
            ..Default::default()
        },
        space: "s1".into(),
        team: "9001".into(),
        parent: None,
    };
    let sub = |mut t: Task, parent: &str| {
        t.parent = Some(parent.into());
        t
    };
    let mut tasks = vec![
        mk(
            "86c1a2b3d",
            Some("SHOP-142"),
            "Checkout fails with an empty cart",
            0,
            1,
            Some(now - day),
            bugs,
            &[&mali],
            &[&bug],
        ),
        mk(
            "86c1a2b3e",
            Some("SHOP-139"),
            "Rate limit the public API",
            0,
            2,
            Some(now),
            sprint,
            &[&mali, &krit],
            &[&backend],
        ),
        sub(
            mk(
                "86c1a2b3m",
                Some("SHOP-140"),
                "Add a Redis-backed limiter",
                0,
                3,
                Some(now + 2 * day),
                sprint,
                &[&krit],
                &[&backend],
            ),
            "86c1a2b3e",
        ),
        mk(
            "86c1a2b3g",
            Some("SHOP-131"),
            "Dark mode for the admin pages",
            0,
            4,
            None,
            sprint,
            &[&mali],
            &[&ui_tag],
        ),
        mk(
            "86c1a2b3n",
            Some("SHOP-145"),
            "แก้ข้อความแจ้งเตือนเมื่อชำระเงินไม่สำเร็จ",
            0,
            3,
            Some(now + 3 * day),
            bugs,
            &[&mali, &nok],
            &[&ux],
        ),
        mk(
            "86c1a2b3f",
            Some("SHOP-137"),
            "[Checkout v2] Show order totals in the user's currency",
            1,
            3,
            Some(now + 5 * day),
            sprint,
            &[&mali, &ann, &krit, &nok],
            &[&frontend],
        ),
        mk(
            "86c1a2b3p",
            Some("SHOP-148"),
            "[Checkout v2] Save the cart between devices",
            1,
            2,
            Some(now + day),
            sprint,
            &[&mali],
            &[&frontend, &backend],
        ),
        mk(
            "86c1a2b3q",
            Some("SHOP-149"),
            "[Checkout v2] หน้าสรุปคำสั่งซื้อแบบใหม่",
            1,
            3,
            None,
            sprint,
            &[&mali, &ann],
            &[],
        ),
        mk(
            "86c1a2b3h",
            Some("SHOP-127"),
            "Orders export times out for big shops",
            2,
            2,
            Some(now - 3 * day),
            bugs,
            &[&ann, &mali],
            &[&bug, &perf, &backend, &ux],
        ),
        sub(
            mk(
                "86c1a2b3r",
                Some("SHOP-141"),
                "Return 429 with Retry-After",
                2,
                3,
                Some(now + day),
                sprint,
                &[&mali],
                &[&backend],
            ),
            "86c1a2b3e",
        ),
        mk(
            "86c1a2b3s",
            Some("SHOP-120"),
            "Coupon codes are case-sensitive",
            3,
            4,
            Some(now + 10 * day),
            bugs,
            &[&nok, &mali],
            &[&bug],
        ),
        mk(
            "86c1a2b3j",
            None,
            "Flaky test: payments webhook retries",
            3,
            0,
            None,
            bugs,
            &[&mali],
            &[],
        ),
    ];
    if arg == "all" {
        tasks.push(mk(
            "86c1a2b3t",
            Some("SHOP-118"),
            "Remove the old checkout page",
            4,
            3,
            Some(now - 5 * day),
            sprint,
            &[&mali],
            &[&frontend],
        ));
        tasks.push(mk(
            "86c1a2b3u",
            Some("SHOP-112"),
            "แปลหน้าตะกร้าสินค้าเป็นภาษาไทย",
            4,
            4,
            None,
            sprint,
            &[&nok, &mali],
            &[&ux],
        ));
        c.filter.status = StatusFilter::All;
    }
    let q = Query {
        team: "9001".into(),
        assignee: Some(7),
        space: None,
        list: None,
        lists: Vec::new(),
        include_closed: arg == "all",
    };
    let mut first = tasks[0].clone();
    first.assignees = vec![mali.clone(), ann.clone()];
    first.tags = vec![bug.clone(), ux.clone()];
    let subtasks = vec![
        sub(
            mk(
                "86c1a2b3k",
                Some("SHOP-143"),
                "Add an empty-cart illustration",
                0,
                4,
                Some(now + 4 * day),
                bugs,
                &[&nok],
                &[&ux],
            ),
            &first.id,
        ),
        sub(
            mk(
                "86c1a2b3v",
                Some("SHOP-144"),
                "Write the regression test",
                4,
                3,
                None,
                bugs,
                &[&mali],
                &[],
            ),
            &first.id,
        ),
    ];
    let comment = |who: &Assignee, text: &str, hours: i64| Comment {
        author: who.name.clone(),
        initials: who.initials.clone(),
        color: who.color.clone(),
        text: text.into(),
        date: Some(now - hours * 3_600_000),
    };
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
                    CheckItem { checklist: "cl1".into(), id: "i2".into(), name: "Show the empty-cart message".into(), resolved: true, depth: 0 },
                    CheckItem { checklist: "cl1".into(), id: "i3".into(), name: "Disable the Checkout button".into(), resolved: false, depth: 1 },
                    CheckItem { checklist: "cl1".into(), id: "i4".into(), name: "อัปเดต changelog".into(), resolved: false, depth: 0 },
                    CheckItem { checklist: "cl1".into(), id: "i5".into(), name: "Ask Ann to try it on staging".into(), resolved: false, depth: 0 },
                ],
            }],
            subtasks,
            comments: vec![
                comment(&mali, "Taking this one.", 2),
                comment(&ann, "Seen in production since Friday's release — about 40 failed checkouts a day.", 20),
                comment(&krit, "Probably the totals helper: it divides by the item count.", 26),
            ],
        }),
    );
    c.tasks = Some((q, Instant::now(), Load::Done(tasks)));
    c.refresh_known();
    if let Some(by) = arg.strip_prefix("by") {
        c.cfg.group_by = by.to_string();
    }
    // every project's branches (made up): checked out on a feature branch, develop exists
    for (path, _) in repos {
        let b = work::Branches {
            local: vec!["develop".into(), "feature/core".into(), "main".into()],
            remote: vec![
                "origin/develop".into(),
                "origin/main".into(),
                "origin/release/1.4".into(),
            ],
            current: Some("feature/core".into()),
            default: Some("main".into()),
        };
        c.branches
            .insert(path.clone(), (Instant::now(), Load::Done(b)));
    }
    match arg {
        "detail" => c.selected = Some(first.id),
        // three tasks an agent already has: working, queued, ready for review
        "busy" | "busydetail" => {
            let repo = repos.first().map(|(p, _)| p.clone()).unwrap_or_default();
            let chat = |state| InChat {
                repo: repo.clone(),
                chat: 1,
                title: "ClickUp: 3 tasks (#86c1a2b3e …)".into(),
                state,
            };
            c.in_chat
                .insert("86c1a2b3e".into(), chat(ChatState::Working));
            c.in_chat
                .insert("86c1a2b3d".into(), chat(ChatState::Queued(2, 3)));
            c.in_chat
                .insert("86c1a2b3f".into(), chat(ChatState::Review));
            if arg == "busydetail" {
                // the task that has a made-up detail
                c.in_chat.insert(first.id.clone(), chat(ChatState::Working));
                c.selected = Some(first.id.clone());
            }
        }
        "start" | "startmerge" => {
            c.ticked = vec!["86c1a2b3e".into(), "86c1a2b3d".into(), "86c1a2b3f".into()];
            // Sprint 12 → the first project; Bugs isn't mapped yet: FoxLayers asks
            if let Some((path, _)) = repos.first() {
                c.cfg.set_list_repo(ListRepo {
                    list_id: "l1".into(),
                    list: "Sprint 12".into(),
                    space_id: "s1".into(),
                    space: "Engineering".into(),
                    repo: path.clone(),
                });
                // a pull request into develop when it's done, ready for the testers — or
                // (`startmerge`) right on feature/core, merged into develop and pushed
                let merge = arg == "startmerge";
                c.cfg.set_prefs(ProjectPrefs {
                    repo: path.clone(),
                    pr: !merge,
                    direct: merge,
                    start: if merge {
                        "feature/core".into()
                    } else {
                        String::new()
                    },
                    merge,
                    merge_push: merge,
                    ..Default::default()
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

/// Which branch a start-bar picker sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pick {
    Start,
    Pr,
    Merge,
}

/// The start bar's "Then:" — what happens once the agent is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Leave,
    Merge,
    Pr,
}

impl Then {
    fn label(self) -> &'static str {
        match self {
            Then::Leave => "Leave it for review",
            Then::Merge => "Merge into",
            Then::Pr => "Open a pull request into",
        }
    }

    fn help(self, one_by_one: bool) -> &'static str {
        match self {
            Then::Leave => "Nothing more: you review it and merge it (with Work right on, its commits are already on that branch)",
            Then::Merge if one_by_one => "After the last task went well: merge the work into the branch you pick — where it's checked out, else in a throw-away copy; a conflict is undone and you're told",
            Then::Merge => "When the agent is done: merge its work into the branch you pick — where it's checked out, else in a throw-away copy; a conflict is undone and you're told",
            Then::Pr if one_by_one => "One by one: one pull request after the last task went well · side by side: one per chat. The done status and the comment wait for it.",
            Then::Pr => "When the agent is done: commit, push and open a pull request. The done status and the comment wait for it.",
        }
    }
}

/// A combo box wide enough for its text.
fn combo_w(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(13.0),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 30.0
}
