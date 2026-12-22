//! Home: the first page when FoxLayers opens, in the FoxTrace look. A page header (greeting, what
//! the agents are doing, New chat / Open project), the "Start a task" card (task, project, base
//! branch, agent + model, Chat | Terminal, Plan first → a new workspace; idea chips), four number
//! tiles (Working · Needs you · Ready for review · AI usage), the agent chats with a filter next
//! to the agent CLIs (plus automations, recent CI and review requests), then tasks (GitHub ·
//! Linear · ClickUp) and projects.
//!
//! Like the views it draws from plain data ([`HomeData`], built by `app/homepage.rs`) and
//! returns [`HomeEvent`]s for the app to apply; what it remembers between frames is in
//! [`HomeState`].

mod composer;
mod side;
pub mod tasks;

use crate::agents::overview::{Group, Ws, WsAct};
use crate::agents::{AgentKind, StartMode};
use crate::look::{self, Kind};
use crate::nav::model::HomeItem;
use crate::shell::model::{self, Counts};
use crate::theme::{self, pal};
use crate::usage;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Id, Rect, RichText, Sense, Stroke};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

pub use composer::{BoxOpts, Composer};

/// What Home asks the app to do.
pub enum HomeEvent {
    /// Start a chat (an empty `prompt` = an empty chat) and show it.
    Start(Start),
    /// The New chat dialog in this project (None = the current one).
    NewChat(Option<PathBuf>),
    OpenChat(PathBuf, u64),
    /// Open a chat on its Changes tab.
    ViewDiff(PathBuf, u64),
    Act(u64, WsAct),
    /// Open (or switch to) a project → its Source control.
    OpenProject(PathBuf),
    OpenFolder,
    Clone,
    /// Projects page: Local / Remote / Dashboard.
    Projects(crate::tabs::LauncherMode),
    /// An entry of Home's menu (Needs you / Working / Ready for review / Board).
    Go(HomeItem),
    Automations,
    /// The Tasks page (0 GitHub, 1 Linear, 2 ClickUp).
    Tasks(usize),
    /// A GitHub pull request / issue from the inbox.
    OpenItem {
        repo: String,
        number: u64,
        is_pr: bool,
    },
    Usage,
    /// The Settings window (agent profiles, custom agents).
    Settings,
    SignIn,
    /// Sign an agent CLI in (the Sign in window, for the settings new chats use).
    AgentSignIn(AgentKind),
    /// Ticked tasks: one chat working through them (Steps), or a chat each.
    Batch {
        one_by_one: bool,
        picks: Vec<tasks::Pick>,
    },
    /// ✨ Ask an agent on one task: the New chat dialog, prefilled.
    Ask(tasks::Pick),
}

/// What the composer starts.
#[derive(Clone, Debug)]
pub struct Start {
    pub repo: PathBuf,
    pub base: String,
    /// Right in the project's folder on its current branch (no copy).
    pub here: bool,
    pub prompt: String,
    pub kind: AgentKind,
    pub model: String,
    pub mode: StartMode,
    pub plan: bool,
}

/// A project for the composer's picker.
#[derive(Clone, Debug)]
pub struct Pickable {
    pub path: PathBuf,
    pub name: String,
    pub open: bool,
    /// The project's colour (its square on the rail).
    pub color: Color32,
}

/// A project card.
#[derive(Clone, Debug)]
pub struct Card {
    pub path: PathBuf,
    pub name: String,
    pub branch: String,
    pub open: bool,
    pub changes: usize,
    pub ahead: usize,
    pub ci: Option<Ci>,
    pub agents: usize,
    /// "5m" since the last commit / opened.
    pub when: String,
    pub pinned: bool,
    /// The project's colour (its square on the rail).
    pub color: Color32,
}

/// CI state of a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ci {
    Passed,
    Failed,
    Running,
}

impl Ci {
    pub fn from_checks(checks: &[crate::github::Check]) -> Option<Ci> {
        use crate::github::CheckState;
        if checks.is_empty() {
            return None;
        }
        Some(if checks.iter().any(|c| c.state == CheckState::Failure) {
            Ci::Failed
        } else if checks.iter().any(|c| c.state == CheckState::Pending) {
            Ci::Running
        } else {
            Ci::Passed
        })
    }

    /// Line icon, colour and word ("passed").
    pub fn look(self, p: &theme::Palette) -> (&'static str, Color32, &'static str) {
        match self {
            Ci::Passed => ("ccheck", p.green, "passed"),
            Ci::Failed => ("alert", p.red, "failed"),
            Ci::Running => ("refresh", p.yellow, "running"),
        }
    }
}

/// A line of the "Recent CI" box.
#[derive(Clone, Debug)]
pub struct CiRow {
    pub text: String,
    pub ci: Ci,
    pub repo: PathBuf,
}

/// A line of the Automations box.
#[derive(Clone, Debug)]
pub struct AutoRow {
    pub name: String,
    pub when: String,
    pub running: bool,
}

/// A pull request waiting for your review.
#[derive(Clone, Debug)]
pub struct Review {
    pub repo: String,
    pub number: u64,
    pub title: String,
}

/// Everything Home shows, built by the app each frame.
pub struct HomeData<'a> {
    pub ws: &'a [Ws],
    pub cards: Vec<Card>,
    pub pickable: Vec<Pickable>,
    /// Local branches + HEAD of the composer's project (`None` = loading).
    pub branches: Option<(Vec<String>, String)>,
    /// Agent CLIs and whether they're installed (cached by `Agents`, never looked up here).
    pub installed: Vec<(AgentKind, bool)>,
    /// Installed agents that aren't signed in with the settings new chats use
    /// (`Agents::signed_out`, cached — never asked here).
    pub signed_out: Vec<AgentKind>,
    pub last_kind: AgentKind,
    pub last_models: &'a [(AgentKind, String)],
    pub last_mode: StartMode,
    pub usage: &'a [usage::Status],
    pub autos: Vec<AutoRow>,
    pub ci: Vec<CiRow>,
    pub reviews: Vec<Review>,
    pub signed_in: bool,
    pub tasks: tasks::TaskData<'a>,
    /// ClickUp is connected (the Tasks panel opens on it when nothing else is).
    pub clickup_connected: bool,
    /// Projects for the Tasks panel's "in …" picker and ClickUp (open first).
    pub repos: Vec<(PathBuf, String)>,
    /// Chats working right in a project's folder now (project, title): a new one there would
    /// edit the same files.
    pub here_busy: Vec<(PathBuf, String)>,
}

/// Branches of a project that isn't open, read on a thread.
type BranchLoad = (
    Option<Instant>,
    Option<Receiver<(Vec<String>, String)>>,
    Vec<String>,
    String,
);

#[derive(Default)]
pub struct HomeState {
    pub composer: Composer,
    pub tasks: tasks::TasksState,
    branches: HashMap<PathBuf, BranchLoad>,
    /// The Agent chats card's filter: an index into [`FILTERS`].
    chat_filter: usize,
}

impl HomeState {
    /// Local branches + current branch of a project that isn't open (`None` while loading).
    pub fn branches_of(
        &mut self,
        repo: &std::path::Path,
        ctx: &egui::Context,
    ) -> Option<(Vec<String>, String)> {
        let e = self
            .branches
            .entry(repo.to_path_buf())
            .or_insert_with(|| (None, None, Vec::new(), String::new()));
        if let Some(rx) = &e.1 {
            if let Ok((list, head)) = rx.try_recv() {
                e.1 = None;
                e.2 = list;
                e.3 = head;
            }
        }
        if e.1.is_none() && e.0.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            e.0 = Some(Instant::now());
            let (tx, rx) = channel();
            let (dir, ctx) = (repo.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(read_branches(&dir));
                ctx.request_repaint();
            });
            e.1 = Some(rx);
            if e.2.is_empty() {
                return None;
            }
        }
        (!e.2.is_empty() || e.1.is_none()).then(|| (e.2.clone(), e.3.clone()))
    }
}

/// Local branch names and the current branch (libgit2, read only).
fn read_branches(dir: &std::path::Path) -> (Vec<String>, String) {
    let Ok(r) = git2::Repository::open(dir) else {
        return (Vec::new(), String::new());
    };
    let mut list: Vec<String> = r
        .branches(Some(git2::BranchType::Local))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|(b, _)| b.name().ok().flatten().map(String::from))
        .collect();
    list.sort();
    let head = r
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(String::from))
        .unwrap_or_default();
    (list, head)
}

/// Gap between cards.
const GAP: f32 = 16.0;
/// Content wider than this stays this wide (left aligned, like the other pages).
const MAX_W: f32 = 1400.0;
/// Under this the page is one column.
const TWO_COLUMNS: f32 = 900.0;

/// The Home page (fills the central area).
pub fn ui(ui: &mut egui::Ui, st: &mut HomeState, d: &mut HomeData<'_>) -> Vec<HomeEvent> {
    let mut out = Vec::new();
    let p = pal(ui);
    egui::CentralPanel::default()
        .frame(theme::panel(p.base, 0, 0))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("home_scroll")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let side = if ui.available_width() < 760.0 { 24 } else { 40 };
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: side,
                            right: side,
                            top: 28,
                            bottom: 36,
                        })
                        .show(ui, |ui| {
                            let w = ui.available_width().min(MAX_W);
                            column(ui, w, |ui| page(ui, st, d, &mut out));
                        });
                });
        });
    out
}

fn column(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        vec2(w, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(w);
            add(ui);
        },
    );
}

fn page(ui: &mut egui::Ui, st: &mut HomeState, d: &mut HomeData<'_>, out: &mut Vec<HomeEvent>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    header(ui, st, d, out);
    ui.add_space(22.0);
    hero(ui, st, d, out);
    ui.add_space(20.0);
    tiles(ui, d, out);
    ui.add_space(18.0);
    let w = ui.available_width();
    if w >= TWO_COLUMNS {
        // two columns that both grow down (the side cards are usually taller than the chats,
        // so tasks and projects follow the chats instead of waiting under both)
        let left = ((w - GAP) * 0.62).floor();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            column(ui, left, |ui| {
                chats(ui, st, d, out);
                ui.add_space(GAP);
                tasks::panel(ui, &mut st.tasks, d, out);
                ui.add_space(GAP);
                projects(ui, d, out);
            });
            column(ui, w - left - GAP, |ui| side::side(ui, d, out));
        });
    } else {
        chats(ui, st, d, out);
        ui.add_space(GAP);
        side::side(ui, d, out);
        ui.add_space(GAP);
        tasks::panel(ui, &mut st.tasks, d, out);
        ui.add_space(GAP);
        projects(ui, d, out);
    }
}

// ---------------------------------------------------------------------------
// Header, Start a task, numbers
// ---------------------------------------------------------------------------

/// The lead line under the greeting: what the agents are doing, in one sentence.
pub fn lead_text(c: Counts) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.working > 0 {
        parts.push(match c.working {
            1 => "1 agent is working".into(),
            n => format!("{n} agents are working"),
        });
    }
    if c.needs > 0 {
        let first = parts.is_empty();
        parts.push(match (c.needs, first) {
            (1, true) => "1 chat needs you".into(),
            (n, true) => format!("{n} chats need you"),
            (1, false) => "1 needs you".into(),
            (n, false) => format!("{n} need you"),
        });
    }
    if c.ready > 0 {
        let first = parts.is_empty();
        parts.push(match (c.ready, first) {
            (1, true) => "1 chat is ready for review".into(),
            (n, true) => format!("{n} chats are ready for review"),
            (1, false) => "1 is ready for review".into(),
            (n, false) => format!("{n} are ready for review"),
        });
    }
    match parts.len() {
        0 => "No agents at work right now — describe a task below to start one.".into(),
        1 => format!("{}.", parts[0]),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("{} and {last}.", parts.join(", "))
        }
    }
}

fn header(ui: &mut egui::Ui, st: &HomeState, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    use chrono::Timelike;
    let hour = chrono::Local::now().hour();
    let open = d.cards.iter().filter(|c| c.open).count();
    let overline = match open {
        0 => "Home".to_string(),
        1 => "Home · 1 project".to_string(),
        n => format!("Home · {n} projects"),
    };
    let lead = lead_text(model::counts(d.ws));
    let repo = st.composer.chosen(&d.pickable).map(|x| x.path.clone());
    let has_projects = !d.pickable.is_empty();
    // the buttons go under the lead when both don't fit on one line
    let lead_w = ui
        .painter()
        .layout_no_wrap(lead.clone(), FontId::proportional(13.5), Color32::WHITE)
        .size()
        .x;
    if ui.available_width() < lead_w + 340.0 {
        look::page_header(ui, &overline, model::greeting(hour), &lead, |_| {});
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            header_actions(ui, repo, has_projects, out);
        });
    } else {
        look::page_header(ui, &overline, model::greeting(hour), &lead, |ui| {
            header_actions(ui, repo, has_projects, out);
        });
    }
}

/// New chat (the dialog, in the composer's project) and Open project (a menu).
fn header_actions(
    ui: &mut egui::Ui,
    repo: Option<PathBuf>,
    has_projects: bool,
    out: &mut Vec<HomeEvent>,
) {
    let r = look::button(ui, "spark", "New chat", Kind::Primary, false, has_projects);
    if !has_projects {
        r.on_hover_text("Open a project first");
    } else if r
        .on_hover_text(format!(
            "The New chat dialog: agent, model, profile … ({})",
            theme::shortcut("N")
        ))
        .clicked()
    {
        out.push(HomeEvent::NewChat(repo));
    }
    let r = look::button(ui, "folder", "Open project", Kind::Secondary, false, true);
    egui::Popup::menu(&r)
        .id(Id::unique("home_open_project_menu"))
        .show(|ui| open_items(ui, out));
}

/// Open folder / Clone / the Projects pages (Open project's menu and the projects' + card).
fn open_items(ui: &mut egui::Ui, out: &mut Vec<HomeEvent>) {
    ui.set_min_width(230.0);
    if ui
        .button(format!("Open folder…   ({})", theme::shortcut("O")))
        .clicked()
    {
        out.push(HomeEvent::OpenFolder);
        ui.close();
    }
    if ui.button("Clone…").clicked() {
        out.push(HomeEvent::Clone);
        ui.close();
    }
    ui.separator();
    if ui.button("All projects on this computer").clicked() {
        out.push(HomeEvent::Projects(crate::tabs::LauncherMode::Local));
        ui.close();
    }
    if ui.button("Your GitHub repositories").clicked() {
        out.push(HomeEvent::Projects(crate::tabs::LauncherMode::Remote));
        ui.close();
    }
    if ui.button("Dashboard").clicked() {
        out.push(HomeEvent::Projects(crate::tabs::LauncherMode::Overview));
        ui.close();
    }
}

/// The green "Start a task" card around the composer.
fn hero(ui: &mut egui::Ui, st: &mut HomeState, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let over = if p.dark {
        p.accent_hover
    } else {
        look::mix(p.accent, Color32::WHITE, 0.22)
    };
    look::tinted_card(ui, p.accent, |ui| {
        let wide = ui.available_width() >= 560.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            if wide {
                look::icon_tile(ui, "spark", p.accent, 46.0);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(3.0);
                ui.label(look::overline_job("Start a task", over));
                ui.add_space(6.0);
                ui.label(theme::weighted_job(
                    "What should an agent build or fix?",
                    19.0,
                    theme::BOLD,
                    p.text_strong,
                ));
                ui.add_space(12.0);
                st.composer.chat_ui(
                    ui,
                    d,
                    out,
                    BoxOpts {
                        project: true,
                        tasks: false,
                        more: false,
                        ideas: true,
                    },
                );
            });
        });
    });
}

/// Starting points under the composer: (chip, what it puts in the box).
pub(crate) fn ideas(d: &HomeData<'_>) -> Vec<(String, String)> {
    let mut list: Vec<(String, String)> = vec![
        (
            "Fix the latest bug".into(),
            "Find the most recent bug report or failing behaviour in this project, reproduce it, fix it and add a test that covers it.".into(),
        ),
        (
            "Write missing tests".into(),
            "Find the important code that has no tests yet and write focused tests for it. Run the test suite at the end.".into(),
        ),
        (
            "Explain this codebase".into(),
            "Explain how this codebase is organised: the main modules, how data flows between them, and where to start for common changes. Don't change any file.".into(),
        ),
        (
            "Update dependencies".into(),
            "Update the project's dependencies to their latest compatible versions, fix whatever breaks, and run the tests.".into(),
        ),
    ];
    if let Some(r) = d.reviews.first() {
        list.push((
            format!("Review PR #{}", r.number),
            format!(
                "Review pull request #{} of {} (“{}”): fetch it, read the changes and list real problems — bugs, missed edge cases, missing tests — most important first. Don't change any file.",
                r.number, r.repo, r.title
            ),
        ));
    }
    list
}

/// What the AI usage tile shows.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageTile {
    pub label: String,
    pub value: String,
    pub bar: Option<f32>,
    pub foot: String,
}

/// "5-hour window", "weekly limit".
fn window_name(label: &str) -> String {
    match label {
        "5h" => "5-hour window".into(),
        "week" => "weekly limit".into(),
        l => format!("{l} window"),
    }
}

/// The AI usage tile from the usage snapshot: Claude's 5-hour window (else the window that
/// binds first, else the running 5-hour block's tokens), else Codex's, else nothing known.
pub fn usage_tile(snap: &[usage::Status], now: i64) -> UsageTile {
    let default = |fam: usage::Family| {
        snap.iter()
            .find(|s| s.fam == Some(fam) && s.profile.is_none())
    };
    let today = |st: &usage::Status| {
        (st.today.messages > 0).then(|| format!("${:.2} today", st.today.cost))
    };
    if let Some(st) = default(usage::Family::Claude) {
        if let Some(w) = st.window("5h", now).or_else(|| st.worst(now)) {
            let foot: Vec<String> = w
                .resets_at
                .map(|r| format!("resets {}", usage::when(r, now)))
                .into_iter()
                .chain(today(st))
                .collect();
            return UsageTile {
                label: format!("Claude · {}", window_name(&w.label)),
                value: format!("{:.0}%", w.used),
                bar: Some(w.used / 100.0),
                foot: if foot.is_empty() {
                    "of the plan's limit".into()
                } else {
                    foot.join(" · ")
                },
            };
        }
        if let Some(b) = &st.block {
            let foot: Vec<String> =
                std::iter::once(format!("tokens · resets {}", usage::when(b.end, now)))
                    .chain(today(st))
                    .collect();
            return UsageTile {
                label: "Claude · 5-hour block".into(),
                value: usage::short(b.use_.tokens.total()),
                bar: None,
                foot: foot.join(" · "),
            };
        }
    }
    if let Some(st) = default(usage::Family::Codex) {
        if let Some(w) = st.worst(now) {
            return UsageTile {
                label: format!("Codex · {}", window_name(&w.label)),
                value: format!("{:.0}%", w.used),
                bar: Some(w.used / 100.0),
                foot: w
                    .resets_at
                    .map(|r| format!("resets {}", usage::when(r, now)))
                    .unwrap_or_else(|| "of the plan's limit".into()),
            };
        }
    }
    UsageTile {
        label: "AI usage".into(),
        value: "—".into(),
        bar: None,
        foot: if snap.is_empty() {
            "reading the agents' usage files…".into()
        } else {
            "no usage read yet".into()
        },
    }
}

/// Working · Needs you · Ready for review · AI usage.
fn tiles(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let c = model::counts(d.ws);
    let of = |g: Group| d.ws.iter().filter(move |w| w.group == g);
    // Working: steps still to go, the longest running turn
    let steps_left: usize = of(Group::Working)
        .filter_map(|w| w.step)
        .map(|(n, m)| m.saturating_sub(n))
        .sum();
    let longest = of(Group::Working).filter_map(|w| w.secs).max();
    let mut wf: Vec<String> = Vec::new();
    if steps_left > 0 {
        wf.push(match steps_left {
            1 => "1 step left".into(),
            n => format!("{n} steps left"),
        });
    }
    match longest {
        Some(s) if s >= 60 => wf.push(format!("longest {} min", s / 60)),
        Some(_) => wf.push("just started".into()),
        None if c.working > 0 => wf.push("running now".into()),
        None => {}
    }
    let working_foot = if c.working == 0 {
        "no agent working".to_string()
    } else {
        wf.join(" · ")
    };
    let needs_foot = of(Group::NeedsYou)
        .map(|w| w.why.clone())
        .find(|w| !w.is_empty())
        .unwrap_or_else(|| {
            if c.needs == 0 {
                "nothing waiting for you".into()
            } else {
                "open it to answer".into()
            }
        });
    let (files, commits) = of(Group::Ready).fold((0, 0), |a, w| (a.0 + w.files, a.1 + w.commits));
    let ready_foot = if c.ready == 0 {
        "nothing to review yet".to_string()
    } else {
        Some(model::changes_text(files, commits))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ready to merge".into())
    };
    let u = usage_tile(d.usage, usage::now());
    let (nw, nn, nr) = (
        c.working.to_string(),
        c.needs.to_string(),
        c.ready.to_string(),
    );
    let list: [(look::Tile<'_>, HomeEvent, &str); 4] = [
        (
            look::Tile {
                label: "Working",
                icon: "spark",
                value: &nw,
                value_color: None,
                foot: &working_foot,
                bar: None,
            },
            HomeEvent::Go(HomeItem::Working),
            "The chats an agent is working on",
        ),
        (
            look::Tile {
                label: "Needs you",
                icon: "alert",
                value: &nn,
                value_color: (c.needs > 0).then_some(p.yellow),
                foot: &needs_foot,
                bar: None,
            },
            HomeEvent::Go(HomeItem::NeedsYou),
            "The chats that wait for you: a question, an error, your turn",
        ),
        (
            look::Tile {
                label: "Ready for review",
                icon: "ccheck",
                value: &nr,
                value_color: None,
                foot: &ready_foot,
                bar: None,
            },
            HomeEvent::Go(HomeItem::Ready),
            "Finished work with changes — review, merge or open a pull request",
        ),
        (
            look::Tile {
                label: &u.label,
                icon: "bot",
                value: &u.value,
                value_color: None,
                foot: &u.foot,
                bar: u.bar,
            },
            HomeEvent::Usage,
            "AI usage: plan limits and costs of Claude Code and Codex",
        ),
    ];
    let h = if u.bar.is_some() { 128.0 } else { 116.0 };
    let w = ui.available_width();
    let cols = if w >= 720.0 { 4 } else { 2 };
    let tw = ((w - GAP * (cols as f32 - 1.0)) / cols as f32).floor();
    let mut list = Vec::from(list);
    let mut n = 0;
    while !list.is_empty() {
        let row: Vec<_> = list.drain(..cols.min(list.len())).collect();
        if n > 0 {
            ui.add_space(GAP);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (t, ev, tip) in row {
                let id = Id::unique(("home_tile", n));
                n += 1;
                if look::tile_sized(ui, id, &t, &[], tw, h)
                    .on_hover_text(tip)
                    .clicked()
                {
                    out.push(ev);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Agent chats
// ---------------------------------------------------------------------------

/// The Agent chats card's filters and the menu entry each one's "more" link opens.
const FILTERS: [(Option<Group>, HomeItem); 4] = [
    (None, HomeItem::Board),
    (Some(Group::NeedsYou), HomeItem::NeedsYou),
    (Some(Group::Working), HomeItem::Working),
    (Some(Group::Ready), HomeItem::Ready),
];

/// Chats for a filter: needs you first, then working, then ready (idle / merged ones aren't
/// listed, like before).
fn listed(ws: &[Ws], filter: Option<Group>) -> Vec<&Ws> {
    let order = [Group::NeedsYou, Group::Working, Group::Ready];
    order
        .iter()
        .filter(|g| filter.is_none_or(|f| f == **g))
        .flat_map(|g| ws.iter().filter(move |w| w.group == *g))
        .collect()
}

const CHAT_ROWS: usize = 6;
const ROW_H: f32 = 62.0;

fn chats(ui: &mut egui::Ui, st: &mut HomeState, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let c = model::counts(d.ws);
    let labels = [
        format!("All {}", c.needs + c.working + c.ready),
        format!("Needs you {}", c.needs),
        format!("Working {}", c.working),
        format!("Ready {}", c.ready),
    ];
    st.chat_filter = st.chat_filter.min(FILTERS.len() - 1);
    look::card(ui, |ui| {
        look::card_header_with(
            ui,
            "Agent chats",
            |ui| {
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                look::seg(
                    ui,
                    Id::unique("home_chat_filter"),
                    &refs,
                    &mut st.chat_filter,
                );
            },
            |ui| {
                if look::link(ui, "Board")
                    .on_hover_text("Every chat of every project, as cards")
                    .clicked()
                {
                    out.push(HomeEvent::Go(HomeItem::Board));
                }
            },
        );
        let (filter, item) = FILTERS[st.chat_filter];
        let list = listed(d.ws, filter);
        if list.is_empty() {
            empty_note(
                ui,
                match filter {
                    None => "No agent chats yet — describe a task above and an agent starts on it in its own copy of the project.",
                    Some(Group::NeedsYou) => "Nothing waiting for you.",
                    Some(Group::Working) => "No agents working — describe a task above.",
                    _ => "Nothing to review yet — finished work with changes lands here.",
                },
            );
        }
        let shown = list.len().min(CHAT_ROWS);
        for (k, w) in list.iter().take(CHAT_ROWS).enumerate() {
            if k > 0 {
                row_rule(ui);
            }
            chat_row(ui, w, k + 1 == shown && list.len() <= CHAT_ROWS, out);
        }
        if list.len() > CHAT_ROWS {
            row_rule(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    let more = list.len() - CHAT_ROWS;
                    if look::link(ui, &format!("{more} more on the board")).clicked() {
                        out.push(HomeEvent::Go(item));
                    }
                });
        }
        let _ = p;
    });
}

/// A link at the start of a line ("Sign in →"), its text in line with the text above (no pad
/// like [`look::link`]'s).
pub(crate) fn text_link(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let p = pal(ui);
    let g = ui.painter().layout_job(theme::weighted_job(
        label,
        12.5,
        theme::SEMIBOLD,
        Color32::PLACEHOLDER,
    ));
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 22.0), Sense::click());
    let fg = if p.dark { p.accent_hover } else { p.accent };
    let fg = if resp.hovered() {
        look::mix(fg, p.text_strong, 0.35)
    } else {
        fg
    };
    let cy = rect.center().y;
    ui.painter()
        .galley(pos2(rect.left(), cy - g.size().y / 2.0), g, fg);
    crate::icons::paint(
        ui.painter(),
        "right",
        pos2(rect.right() - 6.5, cy),
        13.0,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A card's header — the same height as the ones with a segmented filter, so cards side by
/// side line up.
fn card_head(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    look::card_header_with(ui, title, |_| {}, right);
}

/// A faint line between the rows of a card.
fn row_rule(ui: &mut egui::Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(r, 0.0, look::mix(p.border, p.raised, 0.35));
}

/// A card's "nothing here" line.
fn empty_note(ui: &mut egui::Ui, text: &str) {
    let p = pal(ui);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(12.5).color(p.faint));
        });
}

/// One line of text at a weight, cut with "…" to `max_w`.
fn line_job(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    weight: f32,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = theme::weighted_job(text, size, weight, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(8.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// A row's hover fill (the card's last row keeps its rounded corners).
fn row_hover(ui: &egui::Ui, rect: Rect, last: bool) {
    let p = pal(ui);
    let r = if last {
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: 13,
            se: 13,
        }
    } else {
        egui::CornerRadius::ZERO
    };
    ui.painter().rect_filled(rect, r, p.stripe);
}

/// One chat: status tile, title, where it stands, its chip and the actions Home has.
fn chat_row(ui: &mut egui::Ui, w: &Ws, last: bool, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let resp = ui
        .interact(rect, Id::unique(("home_chat_row", w.id)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return;
    }
    if resp.hovered() {
        row_hover(ui, rect, last);
    }
    let failed = w.why.starts_with("stopped");
    let (icon, color, chip, chip_color) = match w.group {
        Group::NeedsYou if failed => ("alert", p.red, "Stopped", p.red),
        Group::NeedsYou => ("alert", p.yellow, "Needs you", p.yellow),
        Group::Working => ("spark", p.blue, "Working", p.blue),
        Group::Ready => ("ccheck", p.accent, "Ready", p.green),
        Group::Idle | Group::Done => ("chat", p.faint, "Idle", p.faint),
    };
    let tile = Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), vec2(36.0, 36.0));
    look::paint_icon_tile(ui, tile, icon, color);
    // actions, right to left
    let area = Rect::from_min_max(
        pos2(tile.right() + 14.0, rect.top()),
        pos2(rect.right() - 20.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::right_to_left(egui::Align::Center))
            .id_salt(("home_chat_actions", w.id)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    let show_chip = rect.width() >= 600.0;
    chat_actions(&mut child, w, (show_chip, chip, chip_color), out);
    let text_right = child.min_rect().left() - 14.0;
    // title + meta
    let max_w = text_right - area.left();
    let title = line_job(ui, &w.title, 13.5, theme::SEMIBOLD, p.text_strong, max_w);
    let mut meta = vec![
        model::name_of(&w.repo),
        model::short_name(w.kind).to_string(),
    ];
    let progress = model::progress_text(w);
    if !progress.is_empty() {
        meta.push(progress);
    }
    if w.group == Group::Ready && w.cost > 0.0 {
        meta.push(format!("${:.2}", w.cost));
    }
    let meta_c = if w.group == Group::NeedsYou {
        p.subtext
    } else {
        p.faint
    };
    let meta = line_job(ui, &meta.join(" · "), 12.0, 400.0, meta_c, max_w);
    let cy = rect.center().y;
    let painter = ui.painter();
    let th = title.size().y;
    painter.galley(pos2(area.left(), cy - th - 1.0), title, p.text_strong);
    painter.galley(pos2(area.left(), cy + 3.0), meta, meta_c);
    let resp = resp.on_hover_text(format!(
        "{}\n{} · from {}\nClick to open · right-click for more",
        w.title, w.branch, w.base
    ));
    if resp.clicked() {
        out.push(HomeEvent::OpenChat(w.repo.clone(), w.id));
    }
    resp.context_menu(|ui| {
        if ui.button("Open").clicked() {
            out.push(HomeEvent::OpenChat(w.repo.clone(), w.id));
            ui.close();
        }
        if ui.button("View diff").clicked() {
            out.push(HomeEvent::ViewDiff(w.repo.clone(), w.id));
            ui.close();
        }
        if w.group != Group::Working {
            ui.separator();
            if ui.button("Discard…").clicked() {
                out.push(HomeEvent::Act(w.id, WsAct::Discard));
                ui.close();
            }
        }
    });
}

/// A chat row's buttons (right to left: the main one first) and its status chip.
fn chat_actions(
    ui: &mut egui::Ui,
    w: &Ws,
    (show_chip, chip, chip_color): (bool, &str, Color32),
    out: &mut Vec<HomeEvent>,
) {
    let open = || HomeEvent::OpenChat(w.repo.clone(), w.id);
    let diff = || HomeEvent::ViewDiff(w.repo.clone(), w.id);
    match w.group {
        Group::NeedsYou => {
            let label = if w.why.starts_with("asks") {
                "Answer"
            } else {
                "Open"
            };
            if look::button(ui, "", label, Kind::Primary, true, true).clicked() {
                out.push(open());
            }
            if w.files + w.commits > 0
                && look::button(ui, "", "View diff", Kind::Secondary, true, true).clicked()
            {
                out.push(diff());
            }
        }
        Group::Working => {
            if look::button(ui, "", "Open", Kind::Secondary, true, true).clicked() {
                out.push(open());
            }
        }
        Group::Ready => {
            let merge = look::button(ui, "merge", "Merge", Kind::Primary, true, w.can_merge)
                .on_hover_text(format!("Merge the agent's branch into {}", w.base));
            if merge.clicked() {
                out.push(HomeEvent::Act(w.id, WsAct::Merge));
            }
            let pr = look::button(ui, "pr", "", Kind::Secondary, true, w.can_merge)
                .on_hover_text("Pull request: push its branch and open one");
            if pr.clicked() {
                out.push(HomeEvent::Act(w.id, WsAct::Pr));
            }
            if look::button(ui, "", "View diff", Kind::Secondary, true, true).clicked() {
                out.push(diff());
            }
        }
        Group::Idle | Group::Done => {}
    }
    if show_chip && look::chip(ui, chip, chip_color).clicked() {
        out.push(open());
    }
    // how far a working chat is (its steps; a moving stripe when unknown)
    if show_chip && w.group == Group::Working {
        ui.allocate_ui_with_layout(
            vec2(64.0, 4.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| crate::shell::progress_bar(ui, model::fraction(w), chip_color),
        );
    }
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

/// Recent / pinned projects as cards, and "+ Open folder / Clone".
fn projects(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    look::card(ui, |ui| {
        card_head(ui, "Projects", |ui| {
            if look::link(ui, "All projects").clicked() {
                out.push(HomeEvent::Projects(crate::tabs::LauncherMode::Local));
            }
        });
        egui::Frame::new()
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                let w = ui.available_width();
                let gap = 10.0;
                // cards at least ~180 pt wide, 2 to 4 a row
                let cols = (((w + gap) / (180.0 + gap)).floor() as usize).clamp(2, 4);
                let cw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                let n = cols * 2 - 1;
                let mut cells: Vec<Option<&Card>> = d.cards.iter().take(n).map(Some).collect();
                cells.push(None);
                for (k, chunk) in cells.chunks(cols).enumerate() {
                    if k > 0 {
                        ui.add_space(gap);
                    }
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for c in chunk {
                            match c {
                                Some(c) => project_card(ui, c, cw, out),
                                None => add_card(ui, cw, out),
                            }
                        }
                    });
                }
                if d.cards.is_empty() {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Open a folder or clone a repository to start.")
                            .size(12.5)
                            .color(p.faint),
                    );
                }
            });
    });
}

const CARD_H: f32 = 78.0;

fn project_card(ui: &mut egui::Ui, c: &Card, w: f32, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::hover());
    let resp = ui
        .interact(
            rect,
            Id::unique(("home_project", c.path.as_path())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.rect(
        rect,
        12.0,
        if resp.hovered() { p.stripe } else { p.raised },
        Stroke::new(
            1.0,
            if resp.hovered() {
                p.border_strong
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    // the project's square (as on the rail), a dot when it's open
    let sq = Rect::from_min_size(rect.left_top() + vec2(12.0, 12.0), vec2(30.0, 30.0));
    painter.rect_filled(sq, 8.0, crate::nav::model::square_color(c.color));
    painter.text(
        sq.center(),
        egui::Align2::CENTER_CENTER,
        crate::nav::model::initials(&c.name),
        FontId::proportional(11.0),
        Color32::WHITE,
    );
    if c.open {
        let dot = sq.right_bottom() - vec2(1.0, 1.0);
        painter.circle_filled(dot, 5.5, p.raised);
        painter.circle_filled(dot, 3.8, p.green);
    }
    let x = sq.right() + 10.0;
    let right = rect.right() - 12.0;
    let star_w = if c.pinned { 18.0 } else { 0.0 };
    let name = line_job(
        ui,
        &c.name,
        13.5,
        theme::SEMIBOLD,
        p.text_strong,
        right - star_w - x,
    );
    painter.galley(
        pos2(x, rect.top() + 18.0 - name.size().y / 2.0),
        name,
        p.text_strong,
    );
    if c.pinned {
        crate::icons::paint(
            painter,
            "star",
            pos2(right - 6.0, rect.top() + 18.0),
            13.0,
            p.yellow,
        );
    }
    let mut meta = Vec::new();
    if !c.branch.is_empty() {
        meta.push(c.branch.clone());
    }
    if c.changes > 0 {
        meta.push(format!("{} changed", c.changes));
    }
    if c.ahead > 0 {
        meta.push(format!("↑{}", c.ahead));
    }
    let g = line_job(ui, &meta.join(" · "), 12.0, 400.0, p.subtext, right - x);
    painter.galley(pos2(x, rect.top() + 36.0 - g.size().y / 2.0), g, p.subtext);
    // CI · agents · when
    let y3 = rect.top() + 58.0;
    let mut x3 = rect.left() + 12.0;
    if let Some(ci) = c.ci {
        let (icon, col, word) = ci.look(p);
        crate::icons::paint(painter, icon, pos2(x3 + 6.0, y3), 12.0, col);
        let r = painter.text(
            pos2(x3 + 16.0, y3),
            egui::Align2::LEFT_CENTER,
            format!("CI {word}"),
            FontId::proportional(11.5),
            col,
        );
        x3 = r.right() + 10.0;
    }
    let mut rest = Vec::new();
    if c.agents > 0 {
        rest.push(format!(
            "{} agent{}",
            c.agents,
            if c.agents == 1 { "" } else { "s" }
        ));
    }
    if !c.when.is_empty() {
        rest.push(c.when.clone());
    }
    let g = line_job(ui, &rest.join(" · "), 11.5, 400.0, p.faint, right - x3);
    painter.galley(pos2(x3, y3 - g.size().y / 2.0), g, p.faint);
    if resp
        .on_hover_text(format!("{}\nClick to open", c.path.display()))
        .clicked()
    {
        out.push(HomeEvent::OpenProject(c.path.clone()));
    }
}

fn add_card(ui: &mut egui::Ui, w: f32, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::hover());
    let resp = ui
        .interact(rect, Id::unique("home_add_project"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    let c = if resp.hovered() {
        p.accent
    } else {
        p.border_strong
    };
    let r = rect.shrink(0.75);
    for seg in [
        [r.left_top(), r.right_top()],
        [r.right_top(), r.right_bottom()],
        [r.right_bottom(), r.left_bottom()],
        [r.left_bottom(), r.left_top()],
    ] {
        painter.extend(egui::Shape::dashed_line(
            &seg,
            Stroke::new(1.5, c),
            5.0,
            4.0,
        ));
    }
    let fg = if resp.hovered() { p.accent } else { p.subtext };
    let g = painter.layout_job(theme::weighted_job(
        "Open folder / Clone",
        12.5,
        theme::MEDIUM,
        fg,
    ));
    let total = 14.0 + 7.0 + g.size().x;
    let x = rect.center().x - total / 2.0;
    crate::icons::paint(painter, "plus", pos2(x + 7.0, rect.center().y), 14.0, fg);
    painter.galley(pos2(x + 21.0, rect.center().y - g.size().y / 2.0), g, fg);
    egui::Popup::menu(&resp)
        .id(Id::unique("home_add_project_menu"))
        .show(|ui| open_items(ui, out));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: u64, kind: AgentKind, group: Group) -> Ws {
        Ws {
            id,
            repo: PathBuf::from("/r/shop"),
            title: format!("chat {id}"),
            said: String::new(),
            branch: format!("agent/c{id}"),
            base: "main".into(),
            kind,
            model: String::new(),
            group,
            why: String::new(),
            asks: false,
            secs: None,
            step: None,
            files: 0,
            commits: 0,
            cost: 0.0,
            terminal: false,
            queued: 0,
            can_merge: false,
            bg: 0,
            since: None,
        }
    }

    fn counts(working: usize, needs: usize, ready: usize) -> Counts {
        Counts {
            working,
            needs,
            ready,
        }
    }

    #[test]
    fn the_lead_line_reads_like_a_sentence() {
        assert_eq!(
            lead_text(counts(2, 1, 3)),
            "2 agents are working, 1 needs you and 3 are ready for review."
        );
        assert_eq!(lead_text(counts(1, 0, 0)), "1 agent is working.");
        assert_eq!(
            lead_text(counts(0, 2, 1)),
            "2 chats need you and 1 is ready for review."
        );
        assert_eq!(lead_text(counts(0, 0, 1)), "1 chat is ready for review.");
        assert!(lead_text(counts(0, 0, 0)).starts_with("No agents at work"));
    }

    #[test]
    fn chats_are_listed_needs_you_first() {
        let list = [
            ws(1, AgentKind::Claude, Group::Ready),
            ws(2, AgentKind::Claude, Group::Working),
            ws(3, AgentKind::Claude, Group::Idle),
            ws(4, AgentKind::Claude, Group::NeedsYou),
            ws(5, AgentKind::Claude, Group::Done),
        ];
        let ids: Vec<u64> = listed(&list, None).iter().map(|w| w.id).collect();
        assert_eq!(ids, [4, 2, 1], "idle and merged chats aren't listed");
        let ids: Vec<u64> = listed(&list, Some(Group::Working))
            .iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(ids, [2]);
    }

    fn status(fam: usage::Family, windows: Vec<usage::Window>) -> usage::Status {
        usage::Status {
            fam: Some(fam),
            windows,
            found: true,
            ..Default::default()
        }
    }

    fn window(label: &str, used: f32) -> usage::Window {
        usage::Window {
            label: label.into(),
            used,
            resets_at: None,
        }
    }

    #[test]
    fn the_usage_tile_prefers_claudes_five_hour_window() {
        let snap = [
            status(usage::Family::Codex, vec![window("week", 18.0)]),
            status(
                usage::Family::Claude,
                vec![window("week", 70.0), window("5h", 42.0)],
            ),
        ];
        let t = usage_tile(&snap, 0);
        assert_eq!(t.label, "Claude · 5-hour window");
        assert_eq!(t.value, "42%");
        assert_eq!(t.bar, Some(0.42));
        // no Claude window → Codex's
        let t = usage_tile(&snap[..1], 0);
        assert_eq!(
            (t.label.as_str(), t.value.as_str()),
            ("Codex · weekly limit", "18%")
        );
        // nothing known
        let t = usage_tile(&[], 0);
        assert_eq!((t.value.as_str(), t.bar), ("—", None));
    }

    #[test]
    fn an_agents_line_has_its_chats_and_its_window() {
        let list = [
            ws(1, AgentKind::Claude, Group::Working),
            ws(2, AgentKind::Claude, Group::Working),
            ws(3, AgentKind::Codex, Group::NeedsYou),
        ];
        let snap = [status(usage::Family::Claude, vec![window("5h", 42.0)])];
        let (line, busy) = side::agent_line(AgentKind::Claude, &list, &snap, 0);
        assert_eq!(line, "2 chats running · 42% of the 5-hour window");
        assert!(busy);
        let (line, busy) = side::agent_line(AgentKind::Codex, &list, &snap, 0);
        assert_eq!(line, "1 needs you");
        assert!(!busy);
        let (line, _) = side::agent_line(AgentKind::Hermes, &list, &snap, 0);
        assert_eq!(line, "installed on this computer");
    }
}
