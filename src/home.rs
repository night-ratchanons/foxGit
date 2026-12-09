//! Home: the first page when FoxGit opens. Start work in one box (task, project, base branch,
//! agent + model, Chat | Terminal, Plan first → a new workspace), see every agent at a glance
//! (Needs you · Working · Ready for review), pick up tasks (GitHub · Linear · ClickUp), open a
//! project, and keep an eye on AI usage, automations, CI and review requests.
//!
//! Like the views it draws from plain data ([`HomeData`], built by `app/homepage.rs`) and
//! returns [`HomeEvent`]s for the app to apply; what it remembers between frames is in
//! [`HomeState`].

mod composer;
pub mod tasks;

use crate::agents::overview::{Group, Ws, WsAct};
use crate::agents::{AgentKind, StartMode};
use crate::shell::{self, model};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, Color32, RichText, Sense, Stroke};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

pub use composer::Composer;

/// What Home asks the app to do.
pub enum HomeEvent {
    /// Start a chat (an empty `prompt` = an empty chat) and show it.
    Start(Start),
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
    /// The agents board of the current project.
    Board,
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
    SignIn,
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

    pub fn glyph(self, p: &theme::Palette) -> (&'static str, Color32) {
        match self {
            Ci::Passed => ("✔", p.green),
            Ci::Failed => ("✖", p.red),
            Ci::Running => ("●", p.yellow),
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
    pub installed: Vec<(AgentKind, bool)>,
    pub last_kind: AgentKind,
    pub last_models: &'a [(AgentKind, String)],
    pub last_mode: StartMode,
    pub usage: &'a [crate::usage::Status],
    pub autos: Vec<AutoRow>,
    pub ci: Vec<CiRow>,
    pub reviews: Vec<Review>,
    pub signed_in: bool,
    pub tasks: tasks::TaskData<'a>,
    /// ClickUp is connected (the Tasks panel opens on it when nothing else is).
    pub clickup_connected: bool,
    /// Projects for the Tasks panel's "in …" picker and ClickUp (open first).
    pub repos: Vec<(PathBuf, String)>,
}

/// Branches of a project that isn't open, read on a thread.
type BranchLoad = (
    Instant,
    Option<Receiver<(Vec<String>, String)>>,
    Vec<String>,
    String,
);

#[derive(Default)]
pub struct HomeState {
    pub composer: Composer,
    pub tasks: tasks::TasksState,
    branches: HashMap<PathBuf, BranchLoad>,
}

impl HomeState {
    /// Local branches + current branch of a project that isn't open (`None` while loading).
    pub fn branches_of(
        &mut self,
        repo: &std::path::Path,
        ctx: &egui::Context,
    ) -> Option<(Vec<String>, String)> {
        let e = self.branches.entry(repo.to_path_buf()).or_insert_with(|| {
            (
                Instant::now() - Duration::from_secs(3600),
                None,
                Vec::new(),
                String::new(),
            )
        });
        if let Some(rx) = &e.1 {
            if let Ok((list, head)) = rx.try_recv() {
                e.1 = None;
                e.2 = list;
                e.3 = head;
            }
        }
        if e.1.is_none() && e.0.elapsed() > Duration::from_secs(30) {
            e.0 = Instant::now();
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

/// Width of the right column.
const SIDE_W: f32 = 270.0;
const GAP: f32 = 16.0;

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
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 22,
                            right: 22,
                            top: 18,
                            bottom: 22,
                        })
                        .show(ui, |ui| {
                            let w = ui.available_width();
                            if w >= 900.0 {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = GAP;
                                    let main_w = (w - SIDE_W - GAP).min(1100.0);
                                    column(ui, main_w, |ui| main(ui, st, d, &mut out));
                                    column(ui, SIDE_W, |ui| side(ui, d, &mut out));
                                });
                            } else {
                                main(ui, st, d, &mut out);
                                ui.add_space(GAP);
                                side(ui, d, &mut out);
                            }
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

/// A card: raised fill, border, rounded.
pub(crate) fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card's title row: icon + title, a count pill, and room on the right.
pub(crate) fn card_title(
    ui: &mut egui::Ui,
    icon: &str,
    icon_color: Color32,
    title: &str,
    count: Option<usize>,
    right: impl FnOnce(&mut egui::Ui),
) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if !icon.is_empty() {
            ui.label(RichText::new(icon).color(icon_color));
        }
        ui.label(RichText::new(title).strong().color(p.text_strong));
        if let Some(n) = count {
            egui::Frame::new()
                .fill(p.surface1)
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(6, 0))
                .show(ui, |ui| {
                    ui.label(RichText::new(n.to_string()).small().color(p.subtext));
                });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    ui.add_space(4.0);
}

fn thin_rule(ui: &mut egui::Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, p.border);
}

fn main(ui: &mut egui::Ui, st: &mut HomeState, d: &mut HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    use chrono::Timelike;
    let hour = chrono::Local::now().hour();
    ui.label(
        RichText::new(format!(
            "{} — what shall we work on today?",
            model::greeting(hour)
        ))
        .size(20.0)
        .strong()
        .color(p.text_strong),
    );
    ui.label(
        RichText::new(
            "Describe a task and FoxGit opens a new workspace (its own branch + copy of the code) where an AI agent starts on it right away.",
        )
        .color(p.subtext),
    );
    ui.add_space(10.0);
    st.composer.ui(ui, d, out);
    ui.add_space(8.0);
    ideas(ui, st, d);
    ui.add_space(14.0);
    columns(ui, d, out);
    ui.add_space(14.0);
    let w = ui.available_width();
    if w >= 640.0 {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let tw = ((w - 12.0) * 0.56).floor();
            column(ui, tw, |ui| tasks::panel(ui, &mut st.tasks, d, out));
            column(ui, w - tw - 12.0, |ui| projects(ui, d, out));
        });
    } else {
        tasks::panel(ui, &mut st.tasks, d, out);
        ui.add_space(12.0);
        projects(ui, d, out);
    }
}

/// Idea chips under the composer: fill it with a starting point.
fn ideas(ui: &mut egui::Ui, st: &mut HomeState, d: &HomeData<'_>) {
    let p = pal(ui);
    let mut list: Vec<(String, String)> = vec![
        (
            "✨ Fix the latest bug".into(),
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
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (label, text) in list {
            let r = ui
                .add(
                    egui::Button::new(RichText::new(&label).small().color(p.subtext))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(12.0)
                        .min_size(vec2(0.0, 24.0)),
                )
                .on_hover_text(&text);
            if r.clicked() {
                st.composer.fill(&text);
            }
        }
    });
}

/// Needs you · Working · Ready for review.
fn columns(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let pick = |g: Group| -> Vec<&Ws> { d.ws.iter().filter(|w| w.group == g).collect() };
    let cols = [
        (
            Group::NeedsYou,
            "Needs you",
            p.yellow,
            "Nothing waiting for you.",
        ),
        (
            Group::Working,
            "Working",
            p.accent_hover,
            "No agents working — describe a task above.",
        ),
        (
            Group::Ready,
            "Ready for review",
            p.green,
            "Nothing to review yet — finished work with changes lands here.",
        ),
    ];
    let w = ui.available_width();
    let gap = 12.0;
    let stacked = w < 640.0;
    let col_w = if stacked { w } else { (w - gap * 2.0) / 3.0 };
    let mut draw = |ui: &mut egui::Ui, (g, title, color, empty): (Group, &str, Color32, &str)| {
        let list = pick(g);
        column(ui, col_w, |ui| {
            card(ui, |ui| {
                ui.set_min_height(if stacked { 0.0 } else { 150.0 });
                card_title(ui, "●", color, title, Some(list.len()), |_| {});
                if list.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(empty).small().color(p.faint));
                }
                const MAX: usize = 4;
                for (k, w) in list.iter().take(MAX).enumerate() {
                    if k > 0 {
                        ui.add_space(4.0);
                        thin_rule(ui);
                        ui.add_space(4.0);
                    }
                    item(ui, w, out);
                }
                if list.len() > MAX {
                    ui.add_space(4.0);
                    if ui
                        .link(
                            RichText::new(format!("+ {} more on the board", list.len() - MAX))
                                .small(),
                        )
                        .clicked()
                    {
                        out.push(HomeEvent::Board);
                    }
                }
            });
        });
    };
    if stacked {
        for c in cols {
            draw(ui, c);
            ui.add_space(gap);
        }
    } else {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for c in cols {
                draw(ui, c);
            }
        });
    }
}

/// One chat in a status column.
fn item(ui: &mut egui::Ui, w: &Ws, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let r = ui
        .add(
            egui::Label::new(RichText::new(&w.title).strong().color(p.text_strong))
                .truncate()
                .sense(Sense::click()),
        )
        .on_hover_text(format!(
            "{}\n{} · from {}\nClick to open · right-click for more",
            w.title, w.branch, w.base
        ));
    if r.clicked() {
        out.push(HomeEvent::OpenChat(w.repo.clone(), w.id));
    }
    r.context_menu(|ui| {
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
    let mut meta = vec![model::short_name(w.kind).to_string()];
    let progress = model::progress_text(w);
    if !progress.is_empty() {
        meta.push(progress);
    }
    meta.push(model::name_of(&w.repo));
    if w.group == Group::Ready && w.cost > 0.0 {
        meta.push(format!("${:.2}", w.cost));
    }
    ui.add(
        egui::Label::new(RichText::new(meta.join(" · ")).small().color(
            if w.group == Group::NeedsYou {
                p.subtext
            } else {
                p.faint
            },
        ))
        .truncate(),
    );
    ui.add_space(3.0);
    match w.group {
        Group::Working => shell::progress_bar(ui, model::fraction(w), p.accent),
        Group::NeedsYou => {
            ui.horizontal_wrapped(|ui| {
                let label = if w.why.starts_with("asks") {
                    "Answer"
                } else {
                    "Open"
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).small().color(p.yellow))
                            .fill(theme::alpha(p.yellow, 0.12))
                            .stroke(Stroke::new(1.0, theme::alpha(p.yellow, 0.4))),
                    )
                    .clicked()
                {
                    out.push(HomeEvent::OpenChat(w.repo.clone(), w.id));
                }
                if w.files + w.commits > 0
                    && ui
                        .add(egui::Button::new(RichText::new("View diff").small()))
                        .clicked()
                {
                    out.push(HomeEvent::ViewDiff(w.repo.clone(), w.id));
                }
            });
        }
        Group::Ready => {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new("View diff").small()))
                    .clicked()
                {
                    out.push(HomeEvent::ViewDiff(w.repo.clone(), w.id));
                }
                let merge =
                    egui::Button::new(RichText::new("Merge").small().strong().color(p.on_accent))
                        .fill(p.accent)
                        .stroke(Stroke::NONE);
                if ui
                    .add_enabled(w.can_merge, merge)
                    .on_hover_text(format!("Merge the agent's branch into {}", w.base))
                    .clicked()
                {
                    out.push(HomeEvent::Act(w.id, WsAct::Merge));
                }
                if ui
                    .add_enabled(w.can_merge, egui::Button::new(RichText::new("PR").small()))
                    .on_hover_text("Push its branch and open a pull request")
                    .clicked()
                {
                    out.push(HomeEvent::Act(w.id, WsAct::Pr));
                }
            });
        }
        Group::Idle | Group::Done => {}
    }
}

/// Recent / pinned projects as cards, and "+ Open folder / Clone".
fn projects(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    card(ui, |ui| {
        card_title(ui, "🗀", p.yellow, "Projects", None, |ui| {
            if ui.link(RichText::new("All projects").small()).clicked() {
                out.push(HomeEvent::Projects(crate::tabs::LauncherMode::Local));
            }
        });
        let w = ui.available_width();
        let cols = if w > 420.0 { 3 } else { 2 };
        let gap = 8.0;
        let cw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let n = cols * 2 - 1;
        let shown: Vec<&Card> = d.cards.iter().take(n).collect();
        let mut cells: Vec<Option<&Card>> = shown.into_iter().map(Some).collect();
        cells.push(None);
        for chunk in cells.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for c in chunk {
                    match c {
                        Some(c) => project_card(ui, c, cw, out),
                        None => add_card(ui, cw, out),
                    }
                }
            });
            ui.add_space(gap);
        }
        if d.cards.is_empty() {
            ui.label(
                RichText::new("Open a folder or clone a repository to start.")
                    .small()
                    .color(p.faint),
            );
        }
    });
}

const CARD_H: f32 = 64.0;

fn project_card(ui: &mut egui::Ui, c: &Card, w: f32, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        10.0,
        if resp.hovered() { p.surface0 } else { p.base },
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
    let clip = rect.shrink(8.0);
    let pp = painter.with_clip_rect(clip);
    let mut x = rect.left() + 10.0;
    if c.open {
        pp.circle_filled(egui::pos2(x + 3.0, rect.top() + 15.0), 3.0, p.green);
        x += 11.0;
    }
    pp.text(
        egui::pos2(x, rect.top() + 15.0),
        egui::Align2::LEFT_CENTER,
        &c.name,
        egui::FontId::proportional(13.0),
        p.text_strong,
    );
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
    let line2 = meta.join(" · ");
    pp.text(
        egui::pos2(rect.left() + 10.0, rect.top() + 33.0),
        egui::Align2::LEFT_CENTER,
        line2,
        egui::FontId::proportional(11.0),
        p.subtext,
    );
    let mut x3 = rect.left() + 10.0;
    let y3 = rect.top() + 49.0;
    if let Some(ci) = c.ci {
        let (g, col) = ci.glyph(p);
        let r = pp.text(
            egui::pos2(x3, y3),
            egui::Align2::LEFT_CENTER,
            format!("CI {g}"),
            egui::FontId::proportional(11.0),
            col,
        );
        x3 = r.right() + 8.0;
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
    pp.text(
        egui::pos2(x3, y3),
        egui::Align2::LEFT_CENTER,
        rest.join(" · "),
        egui::FontId::proportional(11.0),
        p.faint,
    );
    if c.pinned {
        pp.text(
            egui::pos2(rect.right() - 10.0, rect.top() + 15.0),
            egui::Align2::RIGHT_CENTER,
            "★",
            egui::FontId::proportional(11.0),
            p.yellow,
        );
    }
    if resp
        .on_hover_text(format!("{}\nClick to open", c.path.display()))
        .clicked()
    {
        out.push(HomeEvent::OpenProject(c.path.clone()));
    }
}

fn add_card(ui: &mut egui::Ui, w: f32, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::click());
    let painter = ui.painter();
    let c = if resp.hovered() {
        p.accent
    } else {
        p.border_strong
    };
    let r = rect.shrink(0.5);
    for seg in [
        [r.left_top(), r.right_top()],
        [r.right_top(), r.right_bottom()],
        [r.right_bottom(), r.left_bottom()],
        [r.left_bottom(), r.left_top()],
    ] {
        painter.extend(egui::Shape::dashed_line(
            &seg,
            Stroke::new(1.0, c),
            4.0,
            3.0,
        ));
    }
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "✚  Open folder / Clone",
        egui::FontId::proportional(12.0),
        if resp.hovered() { p.text } else { p.subtext },
    );
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(220.0);
        if ui
            .button(format!("📂  Open folder…   ({})", theme::shortcut("O")))
            .clicked()
        {
            out.push(HomeEvent::OpenFolder);
            ui.close();
        }
        if ui.button("⬇  Clone…").clicked() {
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
    });
}

// ---------------------------------------------------------------------------
// Right column
// ---------------------------------------------------------------------------

fn side(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    ui.spacing_mut().item_spacing.y = 12.0;
    usage_box(ui, d, out);
    card(ui, |ui| {
        card_title(ui, "⏱", p.accent_hover, "Automations", None, |ui| {
            if ui.link(RichText::new("Open").small()).clicked() {
                out.push(HomeEvent::Automations);
            }
        });
        if d.autos.is_empty() {
            ui.label(
                RichText::new("No scheduled runs — e.g. “bump dependencies every night”.")
                    .small()
                    .color(p.faint),
            );
        }
        for (k, a) in d.autos.iter().take(4).enumerate() {
            if k > 0 {
                thin_rule(ui);
            }
            line(
                ui,
                &a.name,
                &a.when,
                if a.running { p.accent_hover } else { p.faint },
            );
        }
    });
    card(ui, |ui| {
        card_title(ui, "◎", p.accent_hover, "Recent CI", None, |_| {});
        if d.ci.is_empty() {
            ui.label(
                RichText::new(if d.signed_in {
                    "No checks yet — CI of your pushes shows up here."
                } else {
                    "Sign in to GitHub to see CI of your projects."
                })
                .small()
                .color(p.faint),
            );
        }
        for (k, c) in d.ci.iter().take(5).enumerate() {
            if k > 0 {
                thin_rule(ui);
            }
            let (g, col) = c.ci.glyph(p);
            let state = match c.ci {
                Ci::Passed => format!("{g} passed"),
                Ci::Failed => format!("{g} failed"),
                Ci::Running => format!("{g} running"),
            };
            if line(ui, &c.text, &state, col).clicked() {
                out.push(HomeEvent::OpenProject(c.repo.clone()));
            }
        }
    });
    card(ui, |ui| {
        card_title(
            ui,
            "📥",
            p.accent_hover,
            "Waiting for your review",
            (!d.reviews.is_empty()).then_some(d.reviews.len()),
            |_| {},
        );
        if !d.signed_in {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Connect GitHub to see review requests.")
                        .small()
                        .color(p.faint),
                );
                if ui.link(RichText::new("Sign in").small()).clicked() {
                    out.push(HomeEvent::SignIn);
                }
            });
        } else if d.reviews.is_empty() {
            ui.label(RichText::new("No review requests.").small().color(p.faint));
        }
        for (k, r) in d.reviews.iter().take(5).enumerate() {
            if k > 0 {
                thin_rule(ui);
            }
            let name = r.repo.rsplit('/').next().unwrap_or(&r.repo);
            if line(ui, &format!("#{} {}", r.number, r.title), name, p.faint).clicked() {
                out.push(HomeEvent::OpenItem {
                    repo: r.repo.clone(),
                    number: r.number,
                    is_pr: true,
                });
            }
        }
    });
}

/// A clickable "left … right" line of a side card.
fn line(ui: &mut egui::Ui, left: &str, right: &str, right_color: Color32) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect.expand2(vec2(4.0, 0.0)), 5.0, p.hover);
    }
    let font = egui::FontId::proportional(12.0);
    let rg = painter.layout_no_wrap(
        right.to_string(),
        egui::FontId::proportional(11.5),
        right_color,
    );
    let rw = rg.size().x;
    painter.galley(
        egui::pos2(rect.right() - rw, rect.center().y - rg.size().y / 2.0),
        rg,
        right_color,
    );
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            rect.min,
            egui::pos2(rect.right() - rw - 8.0, rect.bottom()),
        ))
        .text(
            egui::pos2(rect.left(), rect.center().y),
            egui::Align2::LEFT_CENTER,
            left,
            font,
            p.text,
        );
    resp.on_hover_text(left)
}

/// AI usage: plan windows of Claude / Codex as meters (from the usage chip's snapshot).
fn usage_box(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    card(ui, |ui| {
        card_title(ui, "◔", p.accent_hover, "AI usage", None, |ui| {
            if ui.link(RichText::new("Details").small()).clicked() {
                out.push(HomeEvent::Usage);
            }
        });
        let now = crate::usage::now();
        let mut any = false;
        let mut today: Option<crate::usage::Bucket> = None;
        for st in d.usage {
            let Some(fam) = st.fam else { continue };
            if !st.found && st.windows.is_empty() {
                continue;
            }
            let name = fam.name().trim_end_matches(" Code");
            let who = match &st.profile {
                Some(pr) => format!("{name} ({pr})"),
                None => name.to_string(),
            };
            let mut shown = false;
            for w in st.windows.iter().filter(|w| w.current(now)) {
                let reset = w
                    .resets_at
                    .map(|r| format!(" · resets {}", crate::usage::when(r, now)))
                    .unwrap_or_default();
                meter(
                    ui,
                    &format!("{who} · {}", w.label),
                    &format!("{:.0}%{reset}", w.used),
                    Some(w.used / 100.0),
                );
                shown = true;
            }
            if !shown {
                if let Some(b) = &st.block {
                    meter(
                        ui,
                        &format!("{who} · 5h block"),
                        &format!(
                            "{} tok · resets {}",
                            crate::usage::short(b.use_.tokens.total()),
                            crate::usage::when(b.end, now)
                        ),
                        None,
                    );
                    shown = true;
                }
            }
            any |= shown;
            if fam == crate::usage::Family::Claude && st.profile.is_none() {
                today = Some(st.today.clone());
            }
        }
        if !any {
            ui.label(
                RichText::new(if d.usage.is_empty() {
                    "Reading the agents' local usage files…"
                } else {
                    "No plan limits seen yet — they show once Claude Code or Codex has run."
                })
                .small()
                .color(p.faint),
            );
        }
        if let Some(t) = today.filter(|t| t.messages > 0) {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "Last 24 h: {} messages · ≈ ${:.2} at API prices",
                    t.messages, t.cost
                ))
                .small()
                .color(p.faint),
            );
        }
    });
}

fn meter(ui: &mut egui::Ui, label: &str, value: &str, frac: Option<f32>) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).small().color(p.subtext));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(value).small().strong().color(p.text));
        });
    });
    if let Some(f) = frac {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, p.surface1);
        let color = if f > 0.9 {
            p.red
        } else if f > 0.75 {
            p.yellow
        } else {
            p.accent
        };
        let w = rect.width() * f.clamp(0.0, 1.0);
        if w > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, vec2(w.max(3.0), rect.height())),
                3.0,
                color,
            );
        }
        ui.add_space(2.0);
    }
}
