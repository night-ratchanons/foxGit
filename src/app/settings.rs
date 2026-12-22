//! Settings window: categories on the left (General · Agents · Git & commits · Diff · Safety ·
//! Integrations · Command line · Updates, narrowed by a search box), the chosen one on the right
//! with a title and a line of what it's about. `SettingsState::show(page)` opens it at a
//! category; it remembers the last one.

use super::{Action, FoxGitApp};
use crate::agents::AgentKind;
use crate::git::Op;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, RichText};
use std::path::PathBuf;

/// A category of the Settings window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    General,
    Notifications,
    Agents,
    Git,
    Diff,
    Safety,
    Integrations,
    Cli,
    Updates,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::General,
        Page::Notifications,
        Page::Agents,
        Page::Git,
        Page::Diff,
        Page::Safety,
        Page::Integrations,
        Page::Cli,
        Page::Updates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Notifications => "Notifications",
            Page::Agents => "Agents",
            Page::Git => "Git & commits",
            Page::Diff => "Diff",
            Page::Safety => "Safety",
            Page::Integrations => "Integrations",
            Page::Cli => "Command line",
            Page::Updates => "Updates",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::General => "sliders",
            Page::Notifications => "bell",
            Page::Agents => "bot",
            Page::Git => "branch",
            Page::Diff => "changes",
            Page::Safety => "shield",
            Page::Integrations => "inbox",
            Page::Cli => "term",
            Page::Updates => "download",
        }
    }

    /// The line under the title.
    fn lead(self) -> &'static str {
        match self {
            Page::General => "How FoxLayers looks and behaves, and the editor it opens files in.",
            Page::Notifications => {
                "A notification and a sound when an agent finishes or needs you, and when new work comes in."
            }
            Page::Agents => {
                "The agent new chats start with, separate accounts, your own agents and prompt chips."
            }
            Page::Git => {
                "Who commits are made as, signing, fetching in the background and your own commands."
            }
            Page::Diff => "How changes are shown: side by side or unified, whitespace, tabs, colours.",
            Page::Safety => "What FoxLayers checks before a commit or a push leaves your computer.",
            Page::Integrations => "GitHub accounts, Linear and ClickUp — where tasks come from.",
            Page::Cli => "The foxlayers command in your terminal (and for agents, as an MCP server).",
            Page::Updates => "Which version this is and how new ones arrive.",
        }
    }

    /// Words the search box finds it by (besides its name).
    fn keywords(self) -> &'static str {
        match self {
            Page::General => {
                "appearance theme dark light density compact dense zoom smaller tabs project menu bar wolf keep running window close quit terminal font size editor vscode cursor zed open floating float status capsule bubble overlay pet"
            }
            Page::Notifications => {
                "notifications notification banner system allow permission sound sounds chime alert ding beep volume mute quiet finished needs you new work review ci"
            }
            Page::Agents => {
                "agent claude codex default model profile account config custom snippet prompt chip sign in login log in logged signed orca"
            }
            Page::Git => {
                "author name email identity commit signing gpg ssh sign fetch auto-fetch custom actions commands template"
            }
            Page::Diff => "diff split unified side whitespace tab width syntax colours highlight",
            Page::Safety => "guard secrets keys token big files protected branches push",
            Page::Integrations => {
                "github account token sign in linear clickup tasks watch lists workspace mapping"
            }
            Page::Cli => "cli command line terminal mcp foxlayers foxgit path install",
            Page::Updates => "update version check automatic download install release",
        }
    }
}

/// The pages a search shows: every word of `query` in a page's name or keywords.
pub fn matching(query: &str) -> Vec<Page> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    Page::ALL
        .into_iter()
        .filter(|p| {
            let hay = format!("{} {}", p.label(), p.keywords()).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

#[derive(Default)]
pub struct SettingsState {
    pub open: bool,
    /// The category shown (kept between openings).
    pub page: Page,
    search: String,
    /// Repository the identity fields were read from.
    ident_for: Option<PathBuf>,
    name: String,
    email: String,
    /// What applies when the repository sets nothing (global config).
    inherited: (String, String),
    new_profile: String,
    new_profile_kind: Option<AgentKind>,
    snip_name: String,
    snip_text: String,
    /// Commit signing section.
    pub signing: crate::signing::SettingsUi,
}

impl SettingsState {
    /// Open the window at this category.
    pub fn show(&mut self, page: Page) {
        self.open = true;
        self.page = page;
        self.search.clear();
    }
}

fn read_identity(repo: &git2::Repository) -> (String, String, (String, String)) {
    let get = |c: &git2::Config, k: &str| c.get_string(k).unwrap_or_default();
    let local = repo
        .config()
        .and_then(|c| c.open_level(git2::ConfigLevel::Local))
        .ok();
    let global = git2::Config::open_default().ok();
    let (n, e) = local
        .as_ref()
        .map(|c| (get(c, "user.name"), get(c, "user.email")))
        .unwrap_or_default();
    let inh = global
        .as_ref()
        .map(|c| (get(c, "user.name"), get(c, "user.email")))
        .unwrap_or_default();
    (n, e, inh)
}

fn global_hint(v: &str) -> String {
    if v.is_empty() {
        "not set".into()
    } else {
        format!("{v} (global)")
    }
}

/// A small-caps heading inside a page.
fn heading(ui: &mut egui::Ui, t: &str) {
    let p = pal(ui);
    ui.add_space(14.0);
    ui.label(
        RichText::new(t.to_uppercase())
            .size(11.0)
            .color(p.faint)
            .variation("wght", theme::SEMIBOLD),
    );
    ui.add_space(4.0);
}

/// A two-column grid of label · control.
fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([18.0, 10.0])
        .min_col_width(150.0)
        .show(ui, add);
}

impl FoxGitApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.settings.open {
            return;
        }
        let mut open = true;
        let tab_path = (!self.show_launcher)
            .then(|| self.tabs.get(self.active).map(|t| t.path.clone()))
            .flatten();
        if self.settings.ident_for != tab_path {
            self.settings.ident_for = tab_path.clone();
            if let Some(tab) = self.tabs.get(self.active) {
                let (n, e, inh) = read_identity(&tab.repo.repo);
                self.settings.name = n;
                self.settings.email = e;
                self.settings.inherited = inh;
            }
        }
        let screen = ctx.content_rect();
        let size = vec2(
            (screen.width() - 120.0).clamp(560.0, 900.0),
            (screen.height() - 140.0).clamp(380.0, 640.0),
        );
        egui::Window::new("Settings")
            .open(&mut open)
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(screen.center_top() + vec2(0.0, 70.0))
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // the categories (a search narrows them)
                    ui.vertical(|ui| {
                        ui.set_width(196.0);
                        ui.set_min_height(size.y);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.search)
                                .hint_text("Search settings")
                                .desired_width(186.0),
                        );
                        ui.add_space(6.0);
                        let shown = matching(&self.settings.search);
                        if !shown.is_empty() && !shown.contains(&self.settings.page) {
                            self.settings.page = shown[0];
                        }
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for page in &shown {
                            let on = *page == self.settings.page;
                            if crate::nav::item(
                                ui,
                                page.icon(),
                                page.label(),
                                crate::nav::Right::None,
                                on,
                                0.0,
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                            {
                                self.settings.page = *page;
                            }
                        }
                        if shown.is_empty() {
                            ui.label(
                                RichText::new("Nothing matches")
                                    .small()
                                    .color(pal(ui).faint),
                            );
                        }
                    });
                    ui.separator();
                    // the chosen one
                    ui.vertical(|ui| {
                        let p = pal(ui);
                        let page = self.settings.page;
                        ui.label(
                            RichText::new(page.label())
                                .size(20.0)
                                .color(p.text_strong)
                                .variation("wght", theme::BOLD),
                        );
                        ui.label(RichText::new(page.lead()).color(p.subtext));
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt(("settings_page", page.label()))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width() - 8.0);
                                match page {
                                    Page::General => self.settings_general(ui),
                                    Page::Notifications => self.settings_notifications(ui),
                                    Page::Agents => self.settings_agents(ui, actions),
                                    Page::Git => self.settings_git(ui, tab_path.is_some(), actions),
                                    Page::Diff => crate::diffopts::settings_grid(ui),
                                    Page::Safety => self.settings_safety(ui),
                                    Page::Integrations => self.settings_integrations(ui),
                                    Page::Cli => crate::cli::settings_ui(ui),
                                    Page::Updates => self.settings_updates(ui, ctx),
                                }
                                ui.add_space(12.0);
                            });
                    });
                });
            });
        if !open {
            self.settings.open = false;
            self.settings.ident_for = None;
        }
    }

    /// Notifications: the system's (on / off, in front or not, whether macOS allows them, a test),
    /// then sounds on / off, volume, in front or not, and a sound per event (a list of the
    /// system's sounds + a file of your own; picking one plays it).
    fn settings_notifications(&mut self, ui: &mut egui::Ui) {
        use crate::notifications::{self as notes, Permission};
        use crate::sound::{self, Event, Sound};
        let p = pal(ui);
        heading(ui, "System notifications");
        // read again now and then while this is open: it may change in System Settings
        let now = ui.input(|i| i.time);
        let seen = egui::Id::unique("settings_notify_read");
        if ui
            .data(|d| d.get_temp::<f64>(seen))
            .is_none_or(|t| now - t > 3.0)
        {
            ui.data_mut(|d| d.insert_temp(seen, now));
            notes::refresh();
        }
        let perm = notes::permission();
        let np = &mut self.notify_prefs;
        grid(ui, "settings_notify", |ui| {
            ui.label("Notifications");
            ui.checkbox(
                &mut np.on,
                "When an agent finishes or needs you, CI, review requests, updates",
            );
            ui.end_row();
            ui.label("When");
            ui.add_enabled(
                np.on,
                egui::Checkbox::new(&mut np.in_front, "Also while FoxLayers is in front"),
            )
            .on_hover_text(
                "Off: only while you're in another app, or FoxLayers is closed into the menu bar",
            );
            ui.end_row();
            ui.label("macOS");
            ui.horizontal_wrapped(|ui| {
                let (text, color) = match perm {
                    Permission::Allowed => (
                        "Allowed — they show as FoxLayers; a click opens the chat",
                        p.green,
                    ),
                    Permission::NotAsked => (
                        "Not asked yet — macOS asks the first time one is sent",
                        p.subtext,
                    ),
                    Permission::Denied => ("Turned off for FoxLayers in System Settings", p.yellow),
                    Permission::Unknown => ("Checking…", p.subtext),
                    Permission::Fallback if cfg!(target_os = "macos") => (
                        "Not run from FoxLayers.app (cargo run): shown through Script Editor, \
                         a click doesn't open the chat",
                        p.subtext,
                    ),
                    Permission::Fallback => ("Shown by the system", p.subtext),
                };
                ui.label(RichText::new(text).color(color));
                match perm {
                    Permission::NotAsked if ui.button("Allow…").clicked() => notes::ask(),
                    Permission::Denied if ui.link("Open System Settings…").clicked() => {
                        notes::open_system_settings()
                    }
                    _ => {}
                }
            });
            ui.end_row();
            ui.label("");
            if ui
                .add_enabled(np.on, egui::Button::new("Send a test notification"))
                .on_hover_text("Shows one now, even with FoxLayers in front")
                .clicked()
            {
                notes::send(
                    "FoxLayers",
                    "Notifications work — this is how an agent tells you it's done.",
                    None,
                );
            }
            ui.end_row();
        });
        heading(ui, "Sounds");
        let prefs = &mut self.sounds.prefs;
        grid(ui, "settings_sounds", |ui| {
            ui.label("Sounds");
            ui.checkbox(&mut prefs.on, "Play a sound when something happens");
            ui.end_row();
            ui.label("Volume");
            ui.add_enabled(
                prefs.on,
                egui::Slider::new(&mut prefs.volume, 0.0..=1.0)
                    .trailing_fill(true)
                    .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
                    .custom_parser(|s| {
                        s.trim()
                            .trim_end_matches('%')
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .map(|v| v / 100.0)
                    }),
            );
            ui.end_row();
            ui.label("When");
            ui.add_enabled(
                prefs.on,
                egui::Checkbox::new(&mut prefs.in_front, "Also while FoxLayers is in front"),
            )
            .on_hover_text(
                "Off: only while you're in another app, or FoxLayers is closed into the menu bar",
            );
            ui.end_row();
        });
        heading(ui, "Which sound");
        let have = sound::system_sounds();
        let mut play = None;
        grid(ui, "settings_sound_events", |ui| {
            for e in Event::ALL {
                ui.label(e.label()).on_hover_text(e.hint());
                ui.add_enabled_ui(self.sounds.prefs.on, |ui| {
                    ui.horizontal(|ui| {
                        let cur = self.sounds.prefs.sound(e).clone();
                        let mut new = None;
                        egui::ComboBox::from_id_salt(("settings_sound", e.label()))
                            .selected_text(sound::label(&cur, e, have))
                            .width(220.0)
                            .height(340.0)
                            .show_ui(ui, |ui| {
                                for s in [Sound::Default, Sound::Off] {
                                    let text = sound::label(&s, e, have);
                                    if ui.selectable_label(cur == s, text).clicked() {
                                        new = Some(s);
                                    }
                                }
                                ui.separator();
                                for n in have {
                                    let s = Sound::System(n.name.clone());
                                    if ui.selectable_label(cur == s, &n.name).clicked() {
                                        new = Some(s);
                                    }
                                }
                                ui.separator();
                                if let Sound::File(_) = &cur {
                                    let _ = ui.selectable_label(true, sound::label(&cur, e, have));
                                }
                                if ui.button("Choose a file…").clicked() {
                                    let mut d = rfd::FileDialog::new()
                                        .set_title("A sound for “".to_string() + e.label() + "”")
                                        .add_filter("Sound", sound::extensions());
                                    if let Sound::File(f) = &cur {
                                        if let Some(dir) = f.parent() {
                                            d = d.set_directory(dir);
                                        }
                                    }
                                    if let Some(f) = d.pick_file() {
                                        new = Some(Sound::File(f));
                                    }
                                }
                            });
                        if let Some(s) = new {
                            *self.sounds.prefs.sound_mut(e) = s;
                            play = Some(e);
                        }
                        let can = sound::resolve(self.sounds.prefs.sound(e), e, have).is_some();
                        if crate::look::button(
                            ui,
                            "play",
                            "",
                            crate::look::Kind::Secondary,
                            true,
                            can,
                        )
                        .on_hover_text("Play it")
                        .clicked()
                        {
                            play = Some(e);
                        }
                    });
                });
                ui.end_row();
            }
        });
        if let Some(e) = play {
            self.sounds.preview(e);
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(if cfg!(target_os = "macos") {
                "The list has macOS' alert sounds and the ones in ~/Library/Sounds. Several \
                 things at once ring once — the most urgent. System notifications are silent \
                 themselves: these sounds are theirs."
            } else {
                "The list has the system's own sounds. Several things at once ring once — the \
                 most urgent."
            })
            .small()
            .color(p.faint),
        );
    }

    fn settings_general(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Appearance");
        grid(ui, "settings_general_look", |ui| {
            ui.label("Theme");
            let mut idx = if self.theme_system {
                0
            } else if self.dark {
                1
            } else {
                2
            };
            if theme::segmented(ui, &["System", "Dark", "Light"], &mut idx) {
                self.theme_system = idx == 0;
                if idx > 0 {
                    self.dark = idx == 1;
                } else if let Some(t) = ui.ctx().system_theme() {
                    self.dark = t == egui::Theme::Dark;
                }
                self.apply_theme(ui.ctx());
            }
            ui.end_row();
            ui.label("Density");
            let mut idx = usize::from(self.compact);
            if theme::segmented(ui, &["Comfortable", "Compact"], &mut idx) {
                self.compact = idx == 1;
                ui.ctx().set_zoom_factor(if self.compact {
                    super::COMPACT_ZOOM
                } else {
                    1.0
                });
            }
            ui.end_row();
            ui.label("Project tabs");
            ui.checkbox(&mut self.show_tabs, "Show project tabs")
                .on_hover_text(
                    "Browser-style tabs of the open projects over the window. The sidebar lists \
                     them too; ⌘1…9 and Ctrl+Tab switch projects either way.",
                );
            ui.end_row();
            ui.label("Terminal font size");
            let mut size = crate::terminal::font_size();
            if ui
                .add(
                    egui::DragValue::new(&mut size)
                        .range(10.0..=20.0)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" pt"),
                )
                .on_hover_text("Drag or type (10 – 20 pt)")
                .changed()
            {
                crate::terminal::set_font_size(size);
                self.term_font = size;
            }
            ui.end_row();
        });
        if cfg!(target_os = "macos") {
            heading(ui, "Window");
            grid(ui, "settings_general_window", |ui| {
                ui.label("Menu bar");
                ui.checkbox(
                    &mut self.keep_running,
                    "Keep running in the menu bar when the window closes",
                )
                .on_hover_text(
                    "Agents keep working with the window closed; the wolf in the menu bar shows \
                     how they're doing (asleep · running · howling when one needs you · wagging \
                     when work is ready) and brings the window back. Off: closing the window quits.",
                );
                ui.end_row();
                ui.label("Floating status");
                ui.checkbox(
                    &mut self.floating.saved.on,
                    "Keep a FoxLayers status on your screen, over every app",
                )
                .on_hover_text(
                    "A small FoxLayers capsule at the edge of your screen that says what's going \
                     on (1 needs you · 2 working · 1 ready): light runs round its icon while \
                     agents work, it glows yellow when a chat needs you. Click it for every \
                     project's chats; click a chat to answer it in a window of its own (Esc or a \
                     click anywhere else closes it). It stays on screen — with FoxLayers in \
                     front, in another app or closed into the menu bar. Drag it anywhere, onto \
                     any screen. Notifications are speech bubbles above it.",
                );
                ui.end_row();
            });
        }
        heading(ui, "Code editor");
        grid(ui, "settings_general_editor", |ui| {
            ui.label("Open files in");
            let installed = crate::desktop::installed_editors();
            let current = self.editor_pref.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("settings_editor")
                .selected_text(if current.is_empty() {
                    "Automatic".to_string()
                } else {
                    current.clone()
                })
                .width(220.0)
                .show_ui(ui, |ui| {
                    let mut pick =
                        |ui: &mut egui::Ui, value: Option<String>, label: String, enabled: bool| {
                            let sel = self.editor_pref == value;
                            if ui
                                .add_enabled(enabled, egui::Button::selectable(sel, label))
                                .clicked()
                            {
                                self.editor_pref = value.clone();
                                crate::desktop::set_preferred_editor(value);
                            }
                        };
                    let first = installed.first().map(|e| e.0).unwrap_or("none found");
                    pick(ui, None, format!("Automatic ({first})"), true);
                    for (name, _) in crate::desktop::EDITORS {
                        let ok = installed.iter().any(|e| e.0 == name);
                        let label = if ok {
                            name.to_string()
                        } else {
                            format!("{name} — not installed")
                        };
                        pick(ui, Some(name.to_string()), label, ok);
                    }
                });
            ui.end_row();
        });
    }

    fn settings_agents(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let p = pal(ui);
        heading(ui, "New chats");
        grid(ui, "settings_agents_default", |ui| {
            ui.label("Default agent");
            egui::ComboBox::from_id_salt("settings_agent")
                .selected_text(self.agents.last_kind.name())
                .width(220.0)
                .show_ui(ui, |ui| {
                    for k in AgentKind::all() {
                        let label = if k.find().is_some() {
                            k.name().to_string()
                        } else {
                            format!("{} — not installed", k.name())
                        };
                        ui.selectable_value(&mut self.agents.last_kind, k, label);
                    }
                });
            ui.end_row();
        });

        heading(ui, "Sign-in");
        ui.label(
            RichText::new(
                "Whether each agent is signed in with the settings new chats use (the default profile, else its own settings).",
            )
            .small()
            .color(p.faint),
        );
        let ctx = ui.ctx().clone();
        let mut sign_in: Option<(AgentKind, Option<String>)> = None;
        let mut use_found: Option<(AgentKind, crate::agents::signin::Found)> = None;
        for (kind, ok) in self.agents.installed_kinds() {
            if !ok || crate::agents::clis::auth(kind).is_none() {
                continue;
            }
            let state = self.agents.signin_state(kind, &ctx);
            let default = self.agents.default_profile(kind).map(|d| d.name.clone());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(kind.name()).strong().color(p.text_strong));
                use crate::agents::signin::State;
                let (text, c) = match &state {
                    State::In(who) if who.is_empty() => ("✔ signed in".to_string(), p.green),
                    State::In(who) => (format!("✔ signed in as {who}"), p.green),
                    State::Out => ("✗ not signed in".to_string(), p.red),
                    State::Checking => ("checking…".to_string(), p.faint),
                    State::Unknown => ("can't tell".to_string(), p.faint),
                };
                ui.label(RichText::new(text).color(c));
                ui.label(
                    RichText::new(format!(
                        "· {}",
                        crate::agents::signin::place_of(kind, default.as_deref())
                    ))
                    .small()
                    .color(p.faint),
                );
                if ui.small_button("Sign in…").clicked() {
                    sign_in = Some((kind, default.clone()));
                }
                if !matches!(state, State::In(_)) {
                    let current = self
                        .agents
                        .default_profile(kind)
                        .map(|d| d.dir.display().to_string())
                        .unwrap_or_default();
                    let others: Vec<_> = self
                        .agents
                        .exe_path(kind)
                        .map(|e| {
                            crate::agents::signin::found(
                                kind,
                                &e,
                                &self.agents.profiles,
                                &current,
                                &ctx,
                            )
                        })
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|f| matches!(f.state, State::In(_)))
                        .collect();
                    if !others.is_empty() {
                        ui.menu_button("Use a sign-in from this computer ▾", |ui| {
                            for f in others {
                                if ui
                                    .button(f.label())
                                    .on_hover_text(if f.dir.is_empty() {
                                        format!("{}'s own settings", kind.name())
                                    } else {
                                        f.dir.clone()
                                    })
                                    .clicked()
                                {
                                    use_found = Some((kind, f.clone()));
                                    ui.close();
                                }
                            }
                        });
                    }
                }
            });
        }
        if let Some((kind, f)) = use_found {
            self.agents.use_signin(kind, &f, None, &ctx);
        }

        heading(ui, "Profiles");
        ui.label(
            RichText::new(
                "Separate accounts / settings for an agent CLI (its own config folder). Pick one in New chat; the default one is used when you don't.",
            )
            .small()
            .color(p.faint),
        );
        let mut remove = None;
        let mut login = None;
        let mut make_default: Option<(usize, bool)> = None;
        for (i, pr) in self.agents.profiles.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&pr.name).strong().color(p.text_strong));
                ui.label(RichText::new(pr.kind.name()).color(p.subtext));
                ui.label(
                    RichText::new(pr.dir.display().to_string())
                        .small()
                        .color(p.faint),
                )
                .on_hover_text(format!(
                    "{}={}",
                    crate::prompts::Profile::env_var(pr.kind),
                    pr.dir.display()
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                    if crate::agents::clis::auth(pr.kind).is_some() {
                        if ui
                            .small_button("Sign in…")
                            .on_hover_text("Sign the agent in with this profile's settings")
                            .clicked()
                        {
                            sign_in = Some((pr.kind, Some(pr.name.clone())));
                        }
                    } else if ui
                        .small_button("Sign in…")
                        .on_hover_text(
                            "Open the agent with this profile in a terminal (Run panel) to log in",
                        )
                        .clicked()
                    {
                        login = Some(pr.clone());
                    }
                    if ui
                        .selectable_label(pr.default, "Default")
                        .on_hover_text(format!(
                            "New {} chats use this profile when none is picked",
                            pr.kind.name()
                        ))
                        .clicked()
                    {
                        make_default = Some((i, !pr.default));
                    }
                });
            });
        }
        if let Some((kind, profile)) = sign_in {
            if let Err(e) = self
                .agents
                .open_signin(kind, None, profile.as_deref(), &ctx)
            {
                actions.push(Action::Notify(e, false));
            }
        }
        if let Some((i, on)) = make_default {
            let mut v = self.agents.profiles.clone();
            let kind = v[i].kind;
            for (k, pr) in v.iter_mut().enumerate() {
                if pr.kind == kind {
                    pr.default = on && k == i;
                }
            }
            self.agents.set_profiles(v);
        }
        if let Some(i) = remove {
            let mut v = self.agents.profiles.clone();
            v.remove(i);
            self.agents.set_profiles(v);
        }
        if let Some(pr) = login {
            match (self.tabs.get_mut(self.active), pr.kind.find()) {
                (Some(tab), Some(exe)) => {
                    let dir = tab.path.clone();
                    let _ = std::fs::create_dir_all(&pr.dir);
                    tab.run.envs = pr.env();
                    let cmd = crate::agents::shell_quote(&exe.to_string_lossy());
                    if let Err(e) = tab.run.start(
                        &dir,
                        ui.ctx(),
                        &format!("{} · {}", pr.kind.name(), pr.name),
                        Some(&cmd),
                    ) {
                        actions.push(Action::Notify(e, false));
                    }
                    tab.run.envs.clear();
                }
                (None, _) => actions.push(Action::Notify("Open a repository first".into(), false)),
                (_, None) => actions.push(Action::Notify(
                    format!("{} isn't installed", pr.kind.name()),
                    false,
                )),
            }
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.new_profile)
                    .hint_text("Profile name, e.g. work")
                    .desired_width(150.0),
            );
            let kind = self
                .settings
                .new_profile_kind
                .get_or_insert(AgentKind::Claude);
            egui::ComboBox::from_id_salt("settings_profile_kind")
                .selected_text(kind.name())
                .width(120.0)
                .show_ui(ui, |ui| {
                    for k in AgentKind::all()
                        .into_iter()
                        .filter(|k| !crate::prompts::Profile::env_var(*k).is_empty())
                    {
                        ui.selectable_value(kind, k, k.name());
                    }
                });
            let kind = *kind;
            let name = self.settings.new_profile.trim().to_string();
            let taken = self
                .agents
                .profiles
                .iter()
                .any(|x| x.name == name && x.kind == kind);
            if ui
                .add_enabled(!name.is_empty() && !taken, egui::Button::new("Add profile"))
                .clicked()
            {
                let mut v = self.agents.profiles.clone();
                v.push(crate::prompts::Profile {
                    dir: crate::prompts::Profile::default_dir(kind, &name),
                    name,
                    kind,
                    default: false,
                });
                self.agents.set_profiles(v);
                self.settings.new_profile.clear();
            }
        });

        ui.add_space(6.0);
        crate::agents::custom::settings_ui(ui);

        heading(ui, "Prompt snippets");
        ui.label(
            RichText::new(
                "Your own chips above the agent's message box (next to the built-in ones).",
            )
            .small()
            .color(p.faint),
        );
        let mut drop = None;
        for (i, sn) in self.agents.snippets.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&sn.name).strong().color(p.text_strong));
                ui.add(egui::Label::new(RichText::new(&sn.text).small().color(p.faint)).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Remove").clicked() {
                        drop = Some(i);
                    }
                });
            });
        }
        if let Some(i) = drop {
            self.agents.snippets.remove(i);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.snip_name)
                    .hint_text("Name")
                    .desired_width(110.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.snip_text)
                    .hint_text("Message for the agent")
                    .desired_width(230.0),
            );
            let ok = !self.settings.snip_name.trim().is_empty()
                && !self.settings.snip_text.trim().is_empty();
            if ui.add_enabled(ok, egui::Button::new("Add")).clicked() {
                self.agents.snippets.push(crate::prompts::Snippet {
                    name: self.settings.snip_name.trim().to_string(),
                    text: self.settings.snip_text.trim().to_string(),
                });
                self.settings.snip_name.clear();
                self.settings.snip_text.clear();
            }
        });
    }

    fn settings_git(&mut self, ui: &mut egui::Ui, in_repo: bool, actions: &mut Vec<Action>) {
        let p = pal(ui);
        heading(ui, "Author for this repository");
        match self.tabs.get(self.active).filter(|_| in_repo) {
            None => {
                ui.label(
                    RichText::new("Open a repository to set its author name and email.")
                        .color(p.faint),
                );
            }
            Some(tab) => {
                ui.label(
                    RichText::new(format!("Commits in {} are made as:", tab.name)).color(p.subtext),
                );
                let inh = self.settings.inherited.clone();
                grid(ui, "settings_git_identity", |ui| {
                    ui.label("Name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.name)
                            .hint_text(global_hint(&inh.0))
                            .desired_width(260.0),
                    );
                    ui.end_row();
                    ui.label("Email");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.email)
                            .hint_text(global_hint(&inh.1))
                            .desired_width(260.0),
                    );
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    let ok = !self.settings.name.trim().is_empty()
                        || !self.settings.email.trim().is_empty();
                    if theme::primary_button(ui, "Save for this repository", ok).clicked() {
                        actions.push(Action::Run(Op::SetIdentity {
                            name: self.settings.name.clone(),
                            email: self.settings.email.clone(),
                        }));
                    }
                    ui.label(
                        RichText::new("Empty = use the global value")
                            .small()
                            .color(p.faint),
                    );
                });
                if self.github.login().is_some()
                    && ui.link("Use my GitHub noreply address").clicked()
                {
                    if let Some(login) = self.github.login() {
                        self.settings.email = format!("{login}@users.noreply.github.com");
                        if self.settings.name.trim().is_empty() {
                            self.settings.name = login.to_string();
                        }
                    }
                }
            }
        }
        ui.add_space(6.0);
        let tab = self.tabs.get(self.active).filter(|_| in_repo);
        crate::signing::settings_section(ui, &mut self.settings.signing, tab, actions);

        heading(ui, "Background fetch");
        grid(ui, "settings_git_fetch", |ui| {
            ui.label("Auto-fetch");
            egui::ComboBox::from_id_salt("settings_fetch")
                .selected_text(match self.auto_fetch_min {
                    0 => "Off".to_string(),
                    m => format!("Every {m} minutes"),
                })
                .width(220.0)
                .show_ui(ui, |ui| {
                    for (m, label) in [
                        (0, "Off"),
                        (5, "Every 5 minutes"),
                        (10, "Every 10 minutes"),
                        (15, "Every 15 minutes"),
                        (30, "Every 30 minutes"),
                    ] {
                        if ui
                            .selectable_value(&mut self.auto_fetch_min, m, label)
                            .clicked()
                        {
                            self.last_auto_fetch = std::time::Instant::now();
                        }
                    }
                });
            ui.end_row();
        });
        ui.add_space(6.0);
        self.wc_settings(ui);
    }

    fn settings_safety(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Before commit & push");
        grid(ui, "settings_safety", |ui| {
            ui.label("Commit & push guard");
            ui.checkbox(
                &mut self.guard_on,
                "Check for secrets, key files and big files first",
            )
            .on_hover_text(
                "API keys and tokens in added lines, .env / key files, files over 50 MB — \
                 FoxLayers asks before committing or pushing them",
            );
            ui.end_row();
            ui.label("Protected branches");
            ui.add(
                egui::TextEdit::singleline(&mut self.protected_branches)
                    .hint_text("main, release/*")
                    .desired_width(220.0),
            )
            .on_hover_text("Ask before pushing straight to these (comma-separated)");
            ui.end_row();
        });
    }

    fn settings_integrations(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        heading(ui, "GitHub");
        ui.horizontal(|ui| {
            match self.github.login() {
                Some(login) => {
                    ui.label(RichText::new(format!("Signed in as {login}")).color(p.text));
                }
                None => {
                    ui.label(RichText::new("Not signed in").color(p.subtext));
                }
            }
            if ui.button("GitHub accounts…").clicked() {
                self.github.open_signin();
            }
        });
        heading(ui, "Linear");
        self.linear.settings_ui(ui);
        heading(ui, "ClickUp");
        let repos = self.clickup_repos();
        self.clickup.settings_ui(ui, &repos);
    }

    fn settings_updates(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let p = pal(ui);
        heading(ui, "This version");
        let mut check_now = false;
        let mut turned_on = false;
        grid(ui, "settings_updates", |ui| {
            ui.label("Version");
            ui.horizontal(|ui| {
                ui.label(crate::update::VERSION);
                if crate::update::enabled()
                    && ui
                        .add_enabled(self.update_rx.is_none(), egui::Button::new("Check now"))
                        .clicked()
                {
                    check_now = true;
                }
            });
            ui.end_row();
            ui.label("Automatic");
            turned_on = ui
                .checkbox(
                    &mut self.auto_update,
                    "Download updates and install them when FoxLayers quits",
                )
                .changed()
                && self.auto_update;
            ui.end_row();
        });
        let note = if crate::update::enabled() {
            self.updater.install().describe()
        } else {
            "This build doesn't check for updates (built on this computer).".into()
        };
        ui.label(RichText::new(note).small().color(p.faint));
        if check_now {
            self.start_update_check(ctx, true);
        }
        if turned_on && matches!(self.updater.stage, crate::update::Stage::Idle) {
            if let Some(rel) = self.update.clone() {
                if self.updater.install().automatic() {
                    self.updater.start(&rel, ctx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_box_finds_pages_by_their_words() {
        assert_eq!(matching(""), Page::ALL.to_vec());
        assert_eq!(matching("clickup"), [Page::Integrations]);
        assert_eq!(matching("Theme"), [Page::General]);
        assert_eq!(matching("signing"), [Page::Git]);
        assert_eq!(matching("whitespace"), [Page::Diff]);
        assert_eq!(matching("protected branches"), [Page::Safety]);
        assert_eq!(matching("mcp"), [Page::Cli]);
        assert_eq!(matching("sound"), [Page::Notifications]);
        assert!(matching("zzz nothing").is_empty());
        // every page has a name, a line under it and an icon that exists
        for p in Page::ALL {
            assert!(!p.label().is_empty() && !p.lead().is_empty());
            assert!(crate::icons::has(p.icon()), "{}", p.icon());
        }
    }
}
