//! Settings → Integrations → ClickUp: the token (connect / disconnect), the workspace, the
//! write-back defaults, and which project each ClickUp List (or a whole Space) works in —
//! with the "in progress" status picked per List.

use super::*;

impl ClickUp {
    /// Settings → Integrations → ClickUp. `repos` = known projects (path, name).
    pub fn settings_ui(&mut self, ui: &mut egui::Ui, repos: &[(PathBuf, String)]) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            // (Settings → Integrations names it; this only marks the top for the demo's scroll)
            let title = ui.allocate_response(egui::vec2(0.0, 0.0), egui::Sense::hover());
            #[cfg(debug_assertions)]
            if std::mem::take(&mut self.demo_scroll) {
                title.scroll_to_me(Some(egui::Align::TOP));
            }
            #[cfg(not(debug_assertions))]
            let _ = title;
            if self.connected() {
                let who = match (&self.me, self.team()) {
                    (Load::Done(u), Some(t)) => format!("connected as {} ({})", u.name, t.name),
                    (Load::Done(u), None) => format!("connected as {}", u.name),
                    (Load::Busy, _) => "checking…".into(),
                    (Load::Failed(e), _) => e.clone(),
                    (Load::Idle, _) => self.cfg.account.clone().unwrap_or_default(),
                };
                let failed = matches!(self.me, Load::Failed(_));
                ui.label(
                    RichText::new(who)
                        .small()
                        .color(if failed { p.red } else { p.green }),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Disconnect").clicked() {
                        self.disconnect();
                    }
                });
            }
        });
        if !self.connected() {
            self.token_form(ui);
            if let Some((text, ok)) = &self.note {
                if !ok {
                    ui.label(RichText::new(text).small().color(p.red));
                }
            }
            return;
        }
        let teams = self.teams.done().cloned().unwrap_or_default();
        if teams.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Workspace").color(p.subtext));
                let cur = self.team().map(|t| t.name).unwrap_or_default();
                egui::ComboBox::from_id_salt("cu_settings_team")
                    .selected_text(cur)
                    .width(200.0)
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
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Defaults:").color(p.subtext));
            ui.checkbox(&mut self.cfg.move_status, "move tasks to “in progress”");
            ui.checkbox(&mut self.cfg.tick, "tick finished checklist items");
            ui.checkbox(&mut self.cfg.comment, "comment when done");
        });
        ui.label(
            RichText::new(
                "For projects that haven't picked their own — the start bar under the ticked tasks \
                 remembers the agent, model and these per project.",
            )
            .small()
            .color(p.faint),
        );
        ui.add_space(6.0);
        // watched Lists: notifications for new / reopened / assigned tasks
        ui.push_id("cu_watch_settings", |ui| {
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.watch_menu(ui, None);
                });
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Projects for ClickUp lists").color(p.subtext));
        let repo_label = |path: &PathBuf| {
            repos
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| path.display().to_string())
        };
        let lists = self.cfg.lists.clone();
        let spaces = self.cfg.spaces.clone();
        if lists.is_empty() && spaces.is_empty() {
            ui.label(
                RichText::new(
                    "None yet — FoxLayers asks the first time you start a task of a list.",
                )
                .small()
                .color(p.faint),
            );
        }
        let mut remove_list: Option<String> = None;
        let mut remove_space: Option<String> = None;
        egui::Grid::new("cu_settings_map")
            .num_columns(4)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                for m in &lists {
                    self.want_statuses(&m.list_id);
                    let place = if m.space.is_empty() {
                        m.list.clone()
                    } else {
                        format!("{} · {}", m.list, m.space)
                    };
                    ui.label(RichText::new(place).color(p.text));
                    let mut repo = m.repo.clone();
                    egui::ComboBox::from_id_salt(("cu_map_list", m.list_id.as_str()))
                        .selected_text(repo_label(&repo))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (path, name) in repos {
                                ui.selectable_value(&mut repo, path.clone(), name);
                            }
                        });
                    if repo != m.repo {
                        self.cfg.set_list_repo(ListRepo { repo, ..m.clone() });
                    }
                    self.settings_status(ui, &m.list_id);
                    if ui.small_button("×").on_hover_text("Forget").clicked() {
                        remove_list = Some(m.list_id.clone());
                    }
                    ui.end_row();
                }
                for m in &spaces {
                    let name = if m.space.is_empty() {
                        "this space".to_string()
                    } else {
                        m.space.clone()
                    };
                    ui.label(RichText::new(format!("Every list of “{name}”")).color(p.text));
                    let mut repo = m.repo.clone();
                    egui::ComboBox::from_id_salt(("cu_map_space", m.space_id.as_str()))
                        .selected_text(repo_label(&repo))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (path, name) in repos {
                                ui.selectable_value(&mut repo, path.clone(), name);
                            }
                        });
                    if repo != m.repo {
                        self.cfg.set_space_repo(SpaceRepo { repo, ..m.clone() });
                    }
                    ui.label(RichText::new("space default").small().color(p.faint));
                    if ui.small_button("×").on_hover_text("Forget").clicked() {
                        remove_space = Some(m.space_id.clone());
                    }
                    ui.end_row();
                }
            });
        if let Some(id) = remove_list {
            self.cfg.lists.retain(|l| l.list_id != id);
        }
        if let Some(id) = remove_space {
            self.cfg.spaces.retain(|s| s.space_id != id);
        }
        // add: a space (and maybe one of its lists) → a project
        let team = self.team().map(|t| t.id).unwrap_or_default();
        self.want_spaces(&team);
        let all_spaces: Vec<Space> = self
            .spaces
            .get(&team)
            .and_then(Load::done)
            .cloned()
            .unwrap_or_default();
        if let Some(sp) = self.new_map.0.clone() {
            self.want_lists(&sp);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Add").color(p.subtext));
            let space_label = self
                .new_map
                .0
                .as_ref()
                .and_then(|id| all_spaces.iter().find(|s| &s.id == id))
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "Space…".into());
            egui::ComboBox::from_id_salt("cu_add_space")
                .selected_text(space_label)
                .width(110.0)
                .show_ui(ui, |ui| {
                    for s in &all_spaces {
                        if ui
                            .selectable_label(self.new_map.0.as_ref() == Some(&s.id), &s.name)
                            .clicked()
                        {
                            self.new_map.0 = Some(s.id.clone());
                            self.new_map.1 = None;
                        }
                    }
                });
            let lists: Vec<Place> = self
                .new_map
                .0
                .as_ref()
                .and_then(|s| self.lists.get(s))
                .and_then(Load::done)
                .cloned()
                .unwrap_or_default();
            let list_label = self
                .new_map
                .1
                .as_ref()
                .and_then(|id| lists.iter().find(|l| &l.id == id))
                .map(|l| l.name.clone())
                .unwrap_or_else(|| "every list".into());
            ui.add_enabled_ui(self.new_map.0.is_some(), |ui| {
                egui::ComboBox::from_id_salt("cu_add_list")
                    .selected_text(list_label)
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.new_map.1.is_none(), "every list")
                            .clicked()
                        {
                            self.new_map.1 = None;
                        }
                        for l in &lists {
                            if ui
                                .selectable_label(self.new_map.1.as_ref() == Some(&l.id), &l.name)
                                .clicked()
                            {
                                self.new_map.1 = Some(l.id.clone());
                            }
                        }
                    });
            });
            ui.label("→");
            let repo_text = self
                .new_map
                .2
                .as_ref()
                .map(repo_label)
                .unwrap_or_else(|| "Project…".into());
            egui::ComboBox::from_id_salt("cu_add_repo")
                .selected_text(repo_text)
                .width(120.0)
                .show_ui(ui, |ui| {
                    for (path, name) in repos {
                        ui.selectable_value(&mut self.new_map.2, Some(path.clone()), name);
                    }
                });
            let ok = self.new_map.0.is_some() && self.new_map.2.is_some();
            if ui.add_enabled(ok, egui::Button::new("Add")).clicked() {
                if let (Some(sp), Some(repo)) = (self.new_map.0.clone(), self.new_map.2.clone()) {
                    let space = all_spaces
                        .iter()
                        .find(|s| s.id == sp)
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    match self.new_map.1.clone() {
                        Some(list_id) => {
                            let list = lists
                                .iter()
                                .find(|l| l.id == list_id)
                                .map(|l| l.name.clone())
                                .unwrap_or_default();
                            self.cfg.set_list_repo(ListRepo {
                                list_id,
                                list,
                                space_id: sp,
                                space,
                                repo,
                            });
                        }
                        None => self.cfg.set_space_repo(SpaceRepo {
                            space_id: sp,
                            space,
                            repo,
                        }),
                    }
                    self.new_map = (None, None, None);
                }
            }
        });
    }

    /// The "in progress" status of a mapped list.
    fn settings_status(&mut self, ui: &mut egui::Ui, list: &str) {
        let p = pal(ui);
        let Some(Load::Done(statuses)) = self.statuses.get(list) else {
            let text = match self.cfg.status_for(list) {
                Some("") => "don't move".to_string(),
                Some(s) => s.to_string(),
                None => "status: automatic".into(),
            };
            ui.label(RichText::new(text).small().color(p.faint));
            return;
        };
        let statuses = statuses.clone();
        let auto = work::choose_progress(&statuses)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let cur = match self.cfg.status_for(list) {
            Some("") => "don't move".to_string(),
            Some(s) => s.to_string(),
            None if auto.is_empty() => "don't move".to_string(),
            None => format!("{auto} (automatic)"),
        };
        egui::ComboBox::from_id_salt(("cu_map_status", list))
            .selected_text(cur)
            .width(150.0)
            .show_ui(ui, |ui| {
                for s in statuses.iter().filter(|s| !s.finished()) {
                    if ui.selectable_label(false, &s.name).clicked() {
                        self.cfg.set_status(list, &s.name);
                    }
                }
                if ui.selectable_label(false, "Don't move").clicked() {
                    self.cfg.set_status(list, "");
                }
                if ui.selectable_label(false, "Automatic").clicked() {
                    self.cfg.statuses.retain(|(l, _)| l != list);
                }
            })
            .response
            .on_hover_text("The status a task of this list moves to when its agent starts");
    }
}
