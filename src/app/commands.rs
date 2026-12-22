//! What the command palette lists, and running a picked command.

use super::{push_dialog_for, Action, Dialog, FoxGitApp, View};
use crate::git::Op;
use crate::palette::{Cmd, Item};
use crate::tabs;
use eframe::egui;
use std::path::Path;

impl FoxGitApp {
    /// "New chat in <project>" for every open project (⌘⇧N lists only these).
    pub(super) fn new_chat_items(&self) -> Vec<Item> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(k, t)| {
                let it = Item::new(
                    "New chat in",
                    format!("New chat in {}", t.name),
                    Cmd::NewChatIn(t.path.clone()),
                );
                if k == self.active {
                    it.hint(crate::shell::new_workspace_shortcut())
                } else {
                    it
                }
            })
            .collect()
    }

    pub(super) fn palette_items(&mut self) -> Vec<Item> {
        let mut v = Vec::new();
        let in_repo = !self.tabs.is_empty() && !self.show_launcher;
        v.push(Item::new("Go to", "Home", Cmd::Home).hint(crate::theme::shortcut("Shift+H")));
        v.push(Item::new(
            "Go to",
            "Tasks of every project — GitHub, Linear, ClickUp",
            Cmd::Tasks,
        ));
        // workspaces: every project's main checkout and its agent chats
        let ws = self.agents.workspaces();
        let nodes = crate::shell::model::tree(&self.shell_projects(), &ws);
        for (label, hint, jump) in crate::shell::model::jump_targets(&nodes, &ws) {
            let cmd = match jump {
                crate::shell::model::Jump::Main(p) => Cmd::OpenMain(p),
                crate::shell::model::Jump::Chat(p, id) => Cmd::OpenChat(p, id),
            };
            v.push(Item::new("Workspace", label, cmd).hint(hint));
        }
        v.extend(self.new_chat_items());
        if in_repo {
            v.push(
                Item::new("Workspace", "New workspace…", Cmd::NewWorkspace)
                    .hint(crate::shell::new_workspace_shortcut()),
            );
            for (view, name) in [
                (View::FileStatus, "Git — Changes"),
                (View::History, "Git — History"),
                (View::GitHub, "GitHub — pull requests & issues"),
                (View::Search, "Code — Search in files"),
                (View::Files, "Code — Files"),
                (View::Agents, "AI — agent chats & board"),
                (View::Tasks, "Tasks of this project"),
            ] {
                v.push(Item::new("Go to", name, Cmd::View(view)));
            }
            v.push(Item::new("Git", "Fetch", Cmd::Fetch));
            v.push(Item::new("Git", "Pull…", Cmd::Pull));
            v.push(Item::new("Git", "Push…", Cmd::Push));
            v.push(Item::new("Git", "New branch…", Cmd::NewBranch));
            v.push(Item::new("Git", "Stash changes…", Cmd::Stash));
            v.push(Item::new("Git", "Clean up branches…", Cmd::CleanupBranches));
            if let Some(plan) = self.undo_plan() {
                v.push(Item::new("Git", format!("↶ {}", plan.label), Cmd::Undo));
            }
            v.push(Item::new("Git", "Undo history…", Cmd::UndoHistory));
            self.wc_palette_items(&mut v);
            v.push(Item::new(
                "Git",
                "Compare branches or commits…",
                Cmd::Compare,
            ));
            v.push(Item::new(
                "Git",
                "Git console — commands and output",
                Cmd::Console,
            ));
            v.push(Item::new(
                "Git",
                "✨ Write commit message with AI",
                Cmd::AiMessage,
            ));
            v.push(Item::new("GitHub", "New pull request…", Cmd::NewPr));
            v.push(Item::new("GitHub", "Actions — workflow runs", Cmd::Actions));
            v.push(Item::new(
                "GitHub",
                "Releases — new release…",
                Cmd::Releases,
            ));
            v.push(Item::new("Agents", "New agent chat…", Cmd::NewAgent));
            v.push(Item::new("Run", "New terminal", Cmd::NewTerminal));
            v.push(Item::new("Open", "Open in code editor", Cmd::OpenEditor));
            v.push(Item::new(
                "Open",
                "Open in Terminal app",
                Cmd::OpenTerminalApp,
            ));
            v.push(Item::new("Open", "Show in file manager", Cmd::Reveal));
            v.extend(crate::repotools::palette_items(&self.tabs[self.active]));
            let tab = &mut self.tabs[self.active];
            for b in tab.refs.locals.iter().filter(|b| !b.is_head) {
                v.push(Item::new(
                    "Checkout",
                    b.name.clone(),
                    Cmd::Checkout(b.name.clone()),
                ));
            }
            let dir = tab.path.clone();
            for t in tab.run.tasks(&dir) {
                v.push(
                    Item::new(
                        "Run",
                        format!("▶ {}", t.label),
                        Cmd::Run(t.label.clone(), t.command.clone()),
                    )
                    .hint(t.command),
                );
            }
        }
        for (i, t) in self.tabs.iter().enumerate() {
            v.push(
                Item::new("Project", t.name.clone(), Cmd::SelectTab(i))
                    .hint(t.path.display().to_string()),
            );
        }
        for pr in tabs::sorted_projects(&self.projects).iter().take(40) {
            if !self
                .tabs
                .iter()
                .any(|t| t.path.display().to_string() == pr.path)
            {
                v.push(
                    Item::new("Open project", pr.name(), Cmd::OpenProject(pr.path.clone()))
                        .hint(pr.path.clone()),
                );
            }
        }
        // tasks: GitHub pull requests / issues for you (the inbox)
        for it in self.inbox.items().iter().take(60) {
            let what = match it.section {
                crate::inbox::Section::Review => "review",
                crate::inbox::Section::Mine => "your PR",
                crate::inbox::Section::Assigned => "assigned",
            };
            v.push(
                Item::new(
                    "Task",
                    format!("#{} {}", it.number, it.title),
                    Cmd::OpenItem(it.repo.clone(), it.number, it.is_pr),
                )
                .hint(format!("{} · {what}", it.repo)),
            );
        }
        // files of the current project (read on a thread; listed once something is typed)
        if let Some(tab) = self.tabs.get(self.active) {
            let path = tab.path.clone();
            v.extend(file_items(&path, self.shell.files(&path)));
        }
        v.push(Item::new(
            "FoxLayers",
            "Dashboard — all projects and agents",
            Cmd::Dashboard,
        ));
        v.push(
            Item::new("ClickUp", "ClickUp tasks", Cmd::ClickUp)
                .hint("tick tasks and hand them to an agent"),
        );
        v.push(Item::new("FoxLayers", "Projects…", Cmd::Projects));
        v.push(Item::new("FoxLayers", "Settings…", Cmd::Settings));
        v.push(Item::new(
            "FoxLayers",
            if self.dark {
                "Light theme"
            } else {
                "Dark theme"
            },
            Cmd::ToggleTheme,
        ));
        v
    }

    pub(super) fn run_cmd(&mut self, cmd: Cmd, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // commands that don't need a repository
        match &cmd {
            Cmd::SelectTab(i) => return self.select_tab(*i),
            Cmd::OpenProject(p) => return self.open_repo(Path::new(p)),
            Cmd::Projects => return self.open_launcher(),
            Cmd::Dashboard => {
                self.open_launcher();
                self.launcher.mode = tabs::LauncherMode::Overview;
                return;
            }
            Cmd::Settings => {
                self.settings.open = true;
                return;
            }
            Cmd::ClickUp => {
                self.open_launcher();
                self.launcher.mode = tabs::LauncherMode::Inbox;
                crate::linear::show_source(ctx, 2);
                return;
            }
            Cmd::ToggleTheme => {
                self.dark = !self.dark;
                self.theme_system = false;
                self.apply_theme(ctx);
                return;
            }
            Cmd::Home => {
                return self.go(
                    crate::nav::model::Place::Home(crate::nav::model::HomeItem::Overview),
                    ctx,
                )
            }
            Cmd::Tasks => return self.go_tasks(None, ctx),
            Cmd::OpenMain(p) => return self.go_main(p, ctx),
            Cmd::OpenChat(p, id) => return self.go_chat(p, *id, ctx),
            Cmd::OpenItem(repo, n, pr) => return self.open_inbox_item(repo, *n, *pr),
            Cmd::ChatLine(..) | Cmd::ArchivedChat(..) => {
                self.open_chat_hit(&cmd, ctx);
                return;
            }
            Cmd::OpenFile(repo, file) => {
                if let Some(i) = self.tab_of(repo) {
                    match crate::editor::EditState::open(&self.tabs[i].path, file) {
                        Ok(st) => self.tabs[i].edit = Some(st),
                        // binary / too big for the quick editor: the code editor
                        Err(_) => {
                            let full = self.tabs[i].path.join(file);
                            if let Err(e) = crate::desktop::open_in_editor(&full, None, None) {
                                self.notify(e, false);
                            }
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        if self.show_launcher || self.tabs.is_empty() {
            return;
        }
        let i = self.active;
        // a command that changes the view leaves Home
        let before = self.tabs[i].view;
        self.run_repo_cmd(cmd, ctx, actions);
        if self.tabs.get(i).is_some_and(|t| t.view != before) {
            self.show_home = false;
        }
    }

    fn run_repo_cmd(&mut self, cmd: Cmd, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let i = self.active;
        match cmd {
            Cmd::View(v) => {
                self.tabs[i].view = v;
                self.show_home = false;
                if v == View::Search {
                    self.tabs[i].find.focus();
                }
            }
            Cmd::NewWorkspace => self.new_workspace(None),
            Cmd::NewChatIn(p) => self.new_workspace(Some(p)),
            Cmd::AskIn(p, text) => {
                self.new_workspace(Some(p));
                self.navui.new_chat.fill(&text);
            }
            Cmd::Actions => {
                self.tabs[i].view = View::GitHub;
                let path = self.tabs[i].path.clone();
                self.hub.show_actions(&path);
            }
            Cmd::Releases => {
                self.tabs[i].view = View::GitHub;
                let path = self.tabs[i].path.clone();
                self.hub.show_releases(&path);
            }
            Cmd::CleanupBranches => actions.push(Action::CleanupBranches),
            Cmd::Undo => actions.push(Action::Undo),
            Cmd::UndoHistory => actions.push(Action::UndoHistory),
            Cmd::Compare => actions.push(crate::compare::palette_action(&self.tabs[i])),
            Cmd::Console => self.show_log = true,
            Cmd::Fetch => actions.push(Action::Run(Op::Fetch)),
            Cmd::Pull => actions.push(Action::Dialog(Dialog::Pull { rebase: false })),
            Cmd::Push => actions.push(Action::Dialog(push_dialog_for(&self.tabs[i]))),
            Cmd::NewBranch => actions.push(Action::Dialog(Dialog::NewBranch {
                name: String::new(),
                start: None,
                start_label: "current HEAD".into(),
                checkout: true,
            })),
            Cmd::Stash => actions.push(Action::Wc(crate::wc::WcAction::StashDialog)),
            Cmd::Wc(a) => actions.push(Action::Wc(a)),
            Cmd::Checkout(b) => actions.push(Action::Run(Op::Checkout(b))),
            Cmd::Run(label, command) => {
                let dir = self.tabs[i].path.clone();
                if let Err(e) = self.tabs[i].run.start(&dir, ctx, &label, Some(&command)) {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            Cmd::NewTerminal => {
                let dir = self.tabs[i].path.clone();
                if let Err(e) = self.tabs[i].run.start(&dir, ctx, "Terminal", None) {
                    self.notify(format!("Could not start a terminal: {e}"), false);
                }
            }
            Cmd::NewAgent => {
                self.tabs[i].view = View::Agents;
                actions.push(Action::NewAgentTask(String::new()));
            }
            Cmd::NewPr => {
                let info = self.hub_info(i);
                self.tabs[i].view = View::GitHub;
                if let Err(e) = self.hub.open_create_for_branch(&info) {
                    self.notify(e, false);
                }
            }
            Cmd::AiMessage => {
                self.tabs[i].view = View::FileStatus;
                actions.push(Action::AiCommitMessage);
            }
            Cmd::OpenEditor => {
                if let Err(e) = crate::desktop::open_in_editor(&self.tabs[i].path, None, None) {
                    self.notify(e, false);
                }
            }
            Cmd::OpenTerminalApp => {
                if let Err(e) = crate::desktop::open_terminal_app(&self.tabs[i].path) {
                    self.notify(e, false);
                }
            }
            Cmd::Reveal => tabs::reveal_in_file_manager(&self.tabs[i].path),
            Cmd::Tool(c) => actions.push(c.into_action()),
            _ => {}
        }
    }
}

/// Jump bar items for a project's files (shown once something is typed).
pub(super) fn file_items(repo: &Path, files: &[String]) -> Vec<Item> {
    files
        .iter()
        .map(|f| {
            Item::new(
                "File",
                f.clone(),
                Cmd::OpenFile(repo.to_path_buf(), f.clone()),
            )
            .typed()
        })
        .collect()
}

#[cfg(debug_assertions)]
impl FoxGitApp {
    /// Dev only: a hidden `FOXGIT_SHOT` window isn't painted by eframe (only `App::logic`
    /// runs), so ask for a full pass every frame — the UI runs and paints as if on screen.
    pub(super) fn shot_logic(&mut self, ctx: &egui::Context) {
        if super::shot_hidden() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    /// Dev only: `FOXGIT_SHOT=/tmp/shot.png` saves a PNG of the window (after `FOXGIT_DEMO`
    /// ran) and quits — for checking UI changes without a screen recorder. The shot is taken
    /// `FOXGIT_SHOT_DELAY` seconds after start (default 2.5, so history / diffs can load).
    pub(super) fn shot_hook(&mut self, ctx: &egui::Context) {
        let Ok(path) = std::env::var("FOXGIT_SHOT") else {
            return;
        };
        let delay = std::env::var("FOXGIT_SHOT_DELAY")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(2.5);
        if !self.shot_asked && ctx.input(|i| i.time) >= delay {
            self.shot_asked = true;
            let ctx2 = ctx.clone();
            ctx.request_screenshot(move |image| {
                if let Err(e) = save_png(&path, &image) {
                    eprintln!("FOXGIT_SHOT: {e}");
                }
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
            });
        }
        ctx.request_repaint();
    }

    /// Dev only: `FOXGIT_DEMO=search:hello | run:dev | changes | palette | settings | dashboard |
    /// update:ready | hubfake[:files|checks] | actions[:running|dispatch] | releases[:new] | guard | cleanup | undo | undohistory | filehist:<path> | blame:<path> | rebase:<rev> | pick | console | msg:<commit message> …`
    /// puts the window in that state once (screenshots without driving the UI).
    pub(super) fn demo_hook(&mut self, ctx: &egui::Context) {
        if self.demo_done || self.tabs.is_empty() {
            return;
        }
        self.demo_done = true;
        let Ok(v) = std::env::var("FOXGIT_DEMO") else {
            return;
        };
        // demos look the same on every machine: light unless a `dark` key says otherwise
        if self.theme_system {
            self.theme_system = false;
            self.dark = false;
            self.apply_theme(ctx);
        }
        for part in v.split(',') {
            let (k, arg) = part.split_once(':').unwrap_or((part, ""));
            // demos of what lives in the Git tab's left column show it
            if [
                "shell",
                "dropmenu",
                "worktrees",
                "submodules",
                "lfs",
                "graphfilter",
                "stashview",
                "tagdetails",
                "renamebranch",
                "setupstream",
                "busybranch",
                "newworktree",
                "removeworktree",
                "lockworktree",
                "flowpaused",
                "gitside",
            ]
            .contains(&k)
            {
                super::chrome::set_git_side_open(ctx, true);
            }
            let i = self.active;
            if self.wc_demo(k, arg, ctx) {
                continue;
            }
            match k {
                // the workspace shell: Home (home:empty = nothing open, no projects),
                // Workspaces (made-up chats), Source control
                "home" => {
                    // home:linear / home:clickup = that tab of the Tasks panel
                    use crate::home::tasks::Source;
                    match arg {
                        "linear" => self.home.tasks.source = Some(Source::Linear),
                        "clickup" => self.home.tasks.source = Some(Source::ClickUp),
                        _ => {}
                    }
                    if arg == "empty" {
                        self.tabs.clear();
                        self.projects.clear();
                        self.active = 0;
                    }
                    self.show_home = true;
                    self.show_launcher = false;
                    if self.tabs.is_empty() {
                        return;
                    }
                }
                "workspaces" => {
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "main".into());
                    self.tabs[i].view = View::Agents;
                    let id = self.agents.demo_fill(&p, &n, &base, "chat");
                    self.tabs[i].agent_chat = if arg == "board" { None } else { id };
                    self.show_home = false;
                }
                "shell" => {
                    self.show_home = false;
                    self.tabs[i].view = if arg == "history" {
                        View::History
                    } else {
                        View::FileStatus
                    };
                }
                // size:<w>x<h> = the window's inner size (narrow layouts)
                "size" => {
                    if let Some((w, h)) = arg.split_once('x') {
                        if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                                w, h,
                            )));
                        }
                    }
                }
                "tabs" => self.show_tabs = true,
                // nav[:git|github|code|tasks|home] = the project menu in each of its states
                "nav" => self.nav_demo(arg, ctx),
                // busy[:push|commit|sync|fetch] = a made-up git job "running" for 5 s with one
                // waiting (nothing runs); jobdone[:fail] = the ✓ / ✕ flash after one
                "busy" => {
                    let title = match arg {
                        "commit" => "Commit",
                        "sync" => "Sync",
                        "fetch" => "Fetch",
                        _ => "Push",
                    };
                    self.running = Some(title.to_string());
                    self.running_tab = Some(self.tabs[i].id);
                    self.running_since =
                        std::time::Instant::now().checked_sub(std::time::Duration::from_secs(5));
                    let dir = self.tabs[i].path.clone();
                    self.queue.push_back(super::Job {
                        tab_id: Some(self.tabs[i].id),
                        dir,
                        kind: super::JobKind::Op(super::Op::Fetch),
                        after: None,
                    });
                }
                "jobdone" => {
                    self.last_job =
                        Some(("Push".to_string(), arg != "fail", std::time::Instant::now()));
                }
                // groups = the sidebar's projects in two groups (the 2nd folded with `fold`),
                // the first chat pinned and the second unread
                "groups" => {
                    let paths: Vec<String> = self
                        .tabs
                        .iter()
                        .map(|t| t.path.display().to_string())
                        .collect();
                    let a = self.nav.add_group("Foxa");
                    let b = self.nav.add_group("Personal");
                    if let Some(p0) = paths.first() {
                        self.nav.move_to_group(p0, Some(a));
                    }
                    if let Some(p1) = paths.get(1) {
                        self.nav.move_to_group(p1, Some(b));
                    }
                    if arg == "fold" {
                        self.nav.groups[b].collapsed = true;
                    }
                    let ws = self.agents.workspaces();
                    if let Some(w) = ws.first() {
                        self.nav.toggle_pin(w.id);
                    }
                    if let Some(w) = ws.get(2) {
                        self.nav.seen.insert(w.id, 0);
                    }
                }
                // bell = the notification popup open (with two made-up lines)
                "bell" => {
                    self.notify("Pushed main to origin".into(), true);
                    self.notify("CI failed on main: tests".into(), false);
                    egui::Popup::open_id(ctx, egui::Id::unique("bell_popup"));
                }
                // projects[:remote] = the Projects page (Local / Remote)
                "projects" => {
                    self.open_launcher();
                    self.launcher.mode = if arg == "remote" {
                        tabs::LauncherMode::Remote
                    } else {
                        tabs::LauncherMode::Local
                    };
                }
                "light" if arg.is_empty() => {
                    self.theme_system = false;
                    self.dark = false;
                    self.apply_theme(ctx);
                }
                // light is the default now: `dark` shows the dark theme
                "dark" if arg.is_empty() => {
                    self.theme_system = false;
                    self.dark = true;
                    self.apply_theme(ctx);
                }
                "changes" => self.tabs[i].view = View::FileStatus,
                "history" => self.tabs[i].view = View::History,
                "github" => self.tabs[i].view = View::GitHub,
                "hubfake" => {
                    self.tabs[i].view = View::GitHub;
                    self.hub.demo_fill(&self.tabs[i].path.clone());
                    self.hub.demo_tab(&self.tabs[i].path.clone(), arg);
                    self.demo_token = true;
                }
                "inbox" => {
                    self.inbox.demo();
                    self.demo_token = true;
                    self.open_launcher();
                    self.launcher.mode = tabs::LauncherMode::Inbox;
                }
                "actions" => {
                    self.tabs[i].view = View::GitHub;
                    self.hub.demo_actions(&self.tabs[i].path.clone(), arg);
                    self.demo_token = true;
                }
                "releases" => {
                    self.tabs[i].view = View::GitHub;
                    self.hub.demo_releases(&self.tabs[i].path.clone(), arg);
                    self.demo_token = true;
                }
                "agents" => self.tabs[i].view = View::Agents,
                "search" => {
                    self.tabs[i].view = View::Search;
                    self.tabs[i].find.search_now(arg);
                }
                "run" => {
                    let dir = self.tabs[i].path.clone();
                    let task = self.tabs[i]
                        .run
                        .tasks(&dir)
                        .into_iter()
                        .find(|t| t.label == arg);
                    let cmd = task.map(|t| t.command);
                    let _ = self.tabs[i].run.start(
                        &dir,
                        ctx,
                        if arg.is_empty() { "Terminal" } else { arg },
                        cmd.as_deref(),
                    );
                }
                "palette" => {
                    self.open_palette(ctx);
                    if !arg.is_empty() {
                        self.palette.demo_query(arg);
                    }
                }
                // settings[:notifications|agents|git|diff|safety|integrations|cli|updates]
                "settings" => {
                    use super::settings::{matching, Page};
                    let page = if arg.is_empty() {
                        Page::General
                    } else {
                        matching(arg).first().copied().unwrap_or_default()
                    };
                    self.settings.show(page);
                }
                // update[:downloading|ready|failed] = toolbar button states, no network
                "update" => {
                    self.update = Some(crate::update::Release {
                        tag_name: "v9.9.9".into(),
                        html_url: "https://example.invalid/releases".into(),
                        draft: false,
                        prerelease: false,
                        assets: Vec::new(),
                        notes: "## What's new\n\n- **Watch ClickUp Lists** — new and reopened tasks get an orange dot\n- Tasks an agent already has say so\n- Faster history on big repositories\n\n## Fixed\n\n- The branch glyph in commit labels".into(),
                        enclosure: None,
                    });
                    // offer / offerready = the update window
                    match arg {
                        "offer" => self.update_offer = true,
                        "offerready" => {
                            self.updater.demo("ready");
                            self.update_offer = true;
                        }
                        "offerdownloading" => {
                            self.updater.demo("downloading");
                            self.update_offer = true;
                        }
                        _ => self.updater.demo(arg),
                    }
                    if arg == "confirm" {
                        self.updater.demo("ready");
                        self.update_confirm = true;
                    }
                }
                "agentsfake" => {
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "main".into());
                    self.tabs[i].view = View::Agents;
                    self.tabs[i].agent_chat = self.agents.demo_fill(&p, &n, &base, arg);
                }
                "clickup" if arg == "chat" => {
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "main".into());
                    self.tabs[i].view = View::Agents;
                    let id = self.agents.demo_fill(&p, &n, &base, "chat");
                    if let Some(id) = id {
                        self.agents.demo_links(id);
                    }
                    self.tabs[i].agent_chat = id;
                }
                // the window closed into the menu bar, as with its ✕
                "tobar" => self.menubar.hide_window(ctx),
                // the real quick panel (its own window) at x = arg, as if the wolf were clicked
                "popoverreal" => {
                    let x = arg.parse().unwrap_or(1600.0);
                    self.popover
                        .toggle(egui::pos2(x, 24.0), ctx.input(|i| i.time));
                    self.menubar.activate();
                }
                // the menu bar wolf's quick panel, drawn inside the window for a screenshot
                "popover" => {
                    self.popover.demo = true;
                    self.popover.toggle(egui::pos2(900.0, 40.0), 0.0);
                }
                // the open chat made a page and an image (after `agentsfake`)
                // the open chat's PR & CI tab (after `agentsfake`)
                "prci" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.show_pr(id);
                    }
                }
                // the open chat's Preview tab on <url> (after `agentsfake`)
                "preview" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        let url = (!arg.is_empty()).then(|| arg.to_string());
                        self.agents.show_preview(id, url);
                    }
                }
                // a long brief sent and another in the box (after `agentsfake`); `big` = ⤢
                "chatlong" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_long(id, arg == "big");
                    }
                }
                // what Claude Code asks / the side chat / a usage-limit pause (after `agentsfake`)
                "chathost" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_host(id, arg);
                    }
                }
                "chatpics" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_pictures(id, arg == "view");
                    }
                }
                // a screenshot attached to the open chat's message and the markup editor open
                // on it with made-up marks (after `agentsfake`); `done` = Done pressed too
                "markup" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_markup(id, arg == "done");
                    }
                }
                // an answer with a table and long list items in the open chat (after `agentsfake`)
                // the open chat isn't signed in (after `agentsfake`); `window` = Sign in too
                "signin" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_signin(id, arg);
                    }
                }
                "chatmd" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_markdown(id);
                    }
                }
                // the open chat runs things in the background: two running, one done, its
                // answer in (after `agentsfake[:workbench]`)
                "background" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_background(id, arg == "open");
                    }
                }
                // the floating status drawn inside the window (its own window never shows in
                // `FOXGIT_SHOT` pictures); `panel` = its panel open, `note` = a speech bubble
                "floating" => self.floating.demo = Some(arg.to_string()),
                // the real floating windows: its panel open, or (`chat`) the open chat's window
                "floatopen" => {
                    let chat = (arg == "chat")
                        .then(|| {
                            self.tabs[i]
                                .agent_chat
                                .map(|id| (self.tabs[i].path.clone(), id))
                        })
                        .flatten();
                    self.floating.demo_open(chat);
                }
                // the Dashboard with the open chat in its dialog (after `agentsfake`)
                "peek" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        let repo = self.tabs[i].path.clone();
                        self.go(
                            crate::nav::model::Place::Home(crate::nav::model::HomeItem::Dashboard),
                            ctx,
                        );
                        self.navui.peek = Some((repo, id));
                    }
                }
                // the open chat's find bar on <query> (after `agentsfake`)
                "chatfind" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.find_in_chat(id, arg, None);
                    }
                }
                // the jump bar searching every chat for <query>, with a made-up discarded chat
                // (in memory only); `chatarchive[:<query>]` = that chat's transcript window
                "chatsearch" | "chatarchive" => {
                    let p = self.tabs[i].path.clone();
                    let key = crate::agents::archive::demo_add(&p);
                    if k == "chatsearch" {
                        self.open_palette(ctx);
                        self.palette
                            .demo_query(if arg.is_empty() { "orders" } else { arg });
                    } else {
                        let q = if arg.is_empty() { "orders" } else { arg };
                        self.navui.chat_search.open_transcript(&key, 3, q);
                    }
                }
                // Mermaid diagrams / charts and shell blocks with ▶ Run in the open chat (after
                // `agentsfake`); `flow|seq|charts|run` = only that answer
                "chatviz" => {
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_viz(id, arg);
                    }
                }
                // text in the open chat's message box (after `agentsfake`), cursor at its end
                "chatinput" => {
                    ctx.all_styles_mut(|s| s.visuals.text_cursor.blink = false);
                    if let Some(id) = self.tabs[i].agent_chat {
                        self.agents.demo_input(id, arg);
                    }
                }
                // ClickUp alerts (watched Lists) on top of a ClickUp / nav demo before it
                "cuwatch" => self.clickup.demo_watch(),
                "clickup" => {
                    let repos = self.clickup_repos();
                    self.clickup.demo(arg, &repos);
                    if arg == "settings" {
                        self.settings.show(super::settings::Page::Integrations);
                    } else {
                        crate::clickup::show_in_inbox(ctx);
                        self.open_launcher();
                        self.launcher.mode = tabs::LauncherMode::Inbox;
                    }
                }
                "linear" => {
                    self.linear.demo(arg == "detail");
                    crate::linear::show_in_inbox(ctx);
                    self.open_launcher();
                    self.launcher.mode = tabs::LauncherMode::Inbox;
                }
                "automations" => {
                    let p = self.tabs[i].path.clone();
                    self.tabs[i].view = View::Agents;
                    self.tabs[i].agent_chat = None;
                    crate::agents::automations::set_page_open(ctx, true);
                    crate::agents::automations::demo(&mut self.agents, &p, arg);
                }
                "newchat" => {
                    self.agents.demo_mode(arg == "terminal");
                    self.tabs[i].view = View::Agents;
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "HEAD".into());
                    self.agents.open_new(&p, &n, &base, "");
                    if arg == "here" {
                        self.agents.demo_here();
                    }
                    if arg == "terminal-start" {
                        self.agents.demo_mode(true);
                        self.agents.open_new(&p, &n, &base, "");
                        self.agents.start_new();
                    }
                }
                "usage" => self.usage.demo(arg == "window"),
                "needsyou" => {
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "main".into());
                    self.tabs[i].view = View::Agents;
                    self.tabs[i].agent_chat = self.agents.demo_fill(&p, &n, &base, arg);
                    self.agents.demo_hooks();
                }
                "customagent" => {
                    crate::agents::custom::demo(ctx);
                    self.settings.show(super::settings::Page::Agents);
                }
                "images" => {
                    let (p, n) = (self.tabs[i].path.clone(), self.tabs[i].name.clone());
                    let base = self.tabs[i]
                        .refs
                        .head_name
                        .clone()
                        .unwrap_or_else(|| "main".into());
                    self.tabs[i].view = View::Agents;
                    if arg == "new" {
                        self.agents.open_new(&p, &n, &base, "");
                        self.agents.demo_images(None);
                    } else {
                        let id = self.agents.demo_fill(&p, &n, &base, "chat");
                        self.agents.demo_images(id);
                        self.tabs[i].agent_chat = id;
                    }
                }
                "cleanup" => self.apply_actions(vec![Action::CleanupBranches], ctx),
                "undo" => self.apply_actions(vec![Action::Undo], ctx),
                "msg" => {
                    self.tabs[i].view = View::FileStatus;
                    self.tabs[i].commit_msg = arg.to_string();
                }
                "console" => {
                    self.show_log = true;
                    let (id, path) = (self.tabs[i].id, self.tabs[i].path.clone());
                    for line in ["status --short --branch", "log --oneline -5"] {
                        if let Ok(args) = crate::git::split_args(line) {
                            self.enqueue(Some(id), path.clone(), super::JobKind::Op(Op::Raw(args)));
                        }
                    }
                }
                // pick = every unstaged file picked (multi-select)
                "pick" => {
                    let t = &mut self.tabs[i];
                    t.view = View::FileStatus;
                    t.file_sel = (
                        false,
                        t.status.unstaged.iter().map(|f| f.path.clone()).collect(),
                    );
                }
                "rebase" => {
                    let base = self.tabs[i]
                        .repo
                        .repo
                        .revparse_single(arg)
                        .ok()
                        .map(|o| o.id().to_string());
                    if let Some(b) = base {
                        self.apply_actions(vec![Action::InteractiveRebase(b)], ctx);
                    }
                }
                "reword" | "squashsel" | "commitsel" | "rewritemenu" => {
                    crate::rewrite::demo(&mut self.tabs[i], k, arg)
                }
                "absorb" | "absorbfake" => {
                    self.tabs[i].view = View::FileStatus;
                    crate::absorb::demo(&mut self.tabs[i], k, ctx);
                }
                // bisect:<bad>..<good> starts a real session in the repository (bisectreset
                // ends it); bisectrun[:cmd] opens the Run command… window
                "bisect" | "bisectreset" => {
                    let (id, path) = (self.tabs[i].id, self.tabs[i].path.clone());
                    let op = match arg.split_once("..") {
                        _ if k == "bisectreset" => Op::BisectReset,
                        Some((bad, good)) => Op::BisectStart {
                            bad: Some(bad.to_string()),
                            good: vec![good.to_string()],
                        },
                        None => Op::BisectStart {
                            bad: (!arg.is_empty()).then(|| arg.to_string()),
                            good: Vec::new(),
                        },
                    };
                    self.enqueue(Some(id), path, super::JobKind::Op(op));
                }
                "bisectrun" => crate::bisect::demo(&mut self.tabs[i], k, arg),
                "filehist" | "blame" => self.apply_actions(
                    vec![Action::FileHistory(arg.to_string(), k == "blame")],
                    ctx,
                ),
                "undohistory" => self.apply_actions(vec![Action::UndoHistory], ctx),
                "compare" | "comparecommits" | "browse" | "restoreconfirm" | "picks" | "histat"
                | "blameat" => self.browse_compare_demo(k, arg, ctx),
                "graphfilter" => crate::histfilter::demo(&mut self.tabs[i], arg, ctx),
                "dropmenu" => crate::branchdnd::demo(ctx, &self.tabs[i], arg),
                "signed" => crate::signing::demo(&mut self.tabs[i]),
                "signsettings" => {
                    self.settings.open = true;
                    self.settings.signing.demo_scroll = true;
                    self.settings.signing.demo_mode = (arg == "ssh").then_some(2);
                }
                "push" => self.dialog = Some(super::push_dialog_for(&self.tabs[i])),
                "guard" => {
                    let f = |what: &str, path: &str, line: Option<usize>, severe: bool| {
                        crate::guard::Finding {
                            what: what.into(),
                            path: path.into(),
                            line,
                            severe,
                        }
                    };
                    let found = [
                        f("GitHub token (ghp_…6789)", "src/config.js", Some(12), true),
                        f("AWS access key (AKIA…MPLE)", "deploy/env.sh", Some(3), true),
                        f(
                            "Environment file (often holds secrets)",
                            ".env.production",
                            None,
                            false,
                        ),
                        f(
                            "Large file (68 MB) — consider Git LFS",
                            "assets/intro.mp4",
                            None,
                            false,
                        ),
                        f(
                            "Pushing straight to the protected branch main",
                            "",
                            None,
                            false,
                        ),
                    ];
                    self.dialog = Some(super::Dialog::Confirm {
                        title: "Possible secret or blocked file".into(),
                        text: crate::guard::report(&found, "Push"),
                        op: Op::Fetch,
                        danger: true,
                    });
                }
                "edit" => {
                    self.tabs[i].edit =
                        crate::editor::EditState::open(&self.tabs[i].path, arg).ok();
                }
                "diff" => crate::diffopts::demo(&mut self.tabs[i], ctx, arg),
                "newpr" => {
                    let mut acts = Vec::new();
                    self.run_cmd(Cmd::NewPr, ctx, &mut acts);
                    if arg == "full" {
                        self.hub.demo_form();
                    }
                }
                "dashboard" => {
                    self.open_launcher();
                    self.launcher.mode = tabs::LauncherMode::Overview;
                }
                "tab" => {
                    if let Ok(n) = arg.parse::<usize>() {
                        self.select_tab(n);
                    }
                }
                "submodules" | "subdiff" | "addsub" | "lfs" | "lfsdiff" | "sparse" => {
                    crate::repotools::demo(&mut self.tabs[i], k, arg)
                }
                "lfsguard" => {
                    self.tabs[i].view = View::FileStatus;
                    self.dialog = self.guard_check(&Op::Commit {
                        message: "Add intro video\n".into(),
                        amend: false,
                        push: false,
                        upstream: None,
                        opts: Default::default(),
                    });
                }
                "cloneopts" => {
                    self.dialog = Some(super::Dialog::Clone {
                        url: "https://github.com/acme/monorepo.git".into(),
                        parent: self.clone_parent.clone(),
                        name: "monorepo".into(),
                    });
                    self.clone_form = Some(crate::sparse::CloneForm::demo(
                        "https://github.com/acme/monorepo.git",
                    ));
                }
                _ if crate::partial::demo(&mut self.tabs[i], ctx, k, arg) => {}
                _ if self.bw_demo(k, arg, ctx) => {}
                _ => {}
            }
        }
    }
}

/// Dev only: writes an egui screenshot as an RGBA PNG.
#[cfg(debug_assertions)]
pub(super) fn save_png(path: &str, image: &egui::ColorImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let [w, h] = image.size;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    writer.write_image_data(&data).map_err(|e| e.to_string())
}
