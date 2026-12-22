//! The agent chat page as an IDE-like workbench: a header (title, pills — branch, base,
//! status + time, model, ClickUp tasks, cost — and one main button that follows the state:
//! ■ Stop / Review & merge ▾ / Answer), the conversation (your messages as bubbles, each turn's
//! tool calls folded into one activity row, a summary card after every turn, a live status line
//! while it works), the composer (Steps tray, attachments, `@` files, `/` snippets, model,
//! Chat | Plan, ⚙ options, Send ⌘↩) and an inspector on the right (Changes / Files / Steps /
//! Info, the chat's terminals under them, Push & PR / Merge in its footer). ⌘B hides it.
//!
//! `Agents::task_view` hands the drawing to [`task_view`]; everything the page needs from
//! `Agents` is read first, then the chat is drawn with the task borrowed, and what needs
//! `Agents` again (fork, retry, restore …) is done at the end. The pure parts (grouping tool
//! lines, turn summaries, the main button, the live line) are in [`model`], unit-tested.
//!
//! Terminal-mode chats (the agent's own interface in the terminal) show the terminal as their
//! main area; the inspector still has Changes / Files / Steps / Info.

mod asks;
mod coderun;
mod composer;
mod convo;
pub mod find;
mod header;
mod inspector;
pub mod model;
mod prci;
pub mod preview;
mod quote;

use super::{AgentKind, Agents, Line, Pane, Role, StartMode, Status, Task, TaskAction};
use crate::theme::{self, pal, Palette};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Response, Sense, Stroke};
use model::{Meta, Outcome, TurnStats};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

/// The chat's reading column: the conversation and the message box are at most this wide,
/// centred (long lines across a wide window are hard to read).
pub(super) const COLUMN: f32 = 860.0;

/// Draw `add` in the reading column, centred in what's left.
pub(super) fn column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let avail = ui.available_width();
    let w = avail.min(COLUMN);
    let pad = ((avail - w) / 2.0).max(0.0).floor();
    let spacing = ui.spacing().item_spacing;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = spacing;
            ui.set_width(w);
            add(ui)
        })
        .inner
    })
    .inner
}

/// Below this width the inspector hides by itself (a button in the header brings it back).
const NARROW: f32 = 760.0;

/// Workbench state of one chat (not saved).
#[derive(Default)]
pub struct ChatState {
    /// Files it had changed when last drawn (None = not drawn yet): going from none to some
    /// opens the inspector once — it starts closed, the chat gets the room.
    pub seen_changes: Option<usize>,
    /// Activity rows shown expanded (by their first log line).
    pub expanded: HashSet<usize>,
    /// When the latest tool call came in (the live line's clock).
    pub last_act: Option<Instant>,
    /// The chat's cost when the running turn started (the turn card shows the difference).
    pub turn_cost0: f64,
    /// Put the keyboard into the composer next frame (⌘L, Answer, 📎).
    pub focus_input: bool,
    /// Open the inspector's terminal next frame (Run tests …).
    pub reveal_term: bool,
    /// The `@` / `/` menu: highlighted entry, and the text it was closed for (Esc).
    menu_sel: usize,
    menu_closed: Option<String>,
    /// Measured heights of conversation rows (first line → height) at `heights_w`.
    heights: HashMap<usize, f32>,
    heights_w: f32,
    /// Files and images for the next message (the chips over the composer's text).
    pub attached: Vec<String>,
    /// Whether the repository has a remote (Push & PR), checked now and then.
    remote: Option<(Instant, bool)>,
    /// Whether the chat's agent program is there (its terminal interface), checked now and then.
    exe_ok: Option<(Instant, bool)>,
    /// The Preview tab: its address, device, Pick, console.
    pub preview: preview::PreviewState,
    /// The message box is big (⤢): most of the chat's height, for a long brief.
    pub big_input: bool,
    /// A picture shown big over the window (one clicked in the conversation).
    pub viewer: Option<crate::preview::Viewer>,
    /// The markup editor (an image chip's ✏, the viewer's Mark up & attach).
    pub markup: Option<super::markup::Editor>,
    /// Files the agent's answers name that can be shown (answer's log line → when looked,
    /// the text's length, the files there): looked at again now and then, not every frame.
    pics: HashMap<usize, AnswerPics>,
    /// A permission being said no to: the note for the agent (by the ask's id).
    pub ask_note: HashMap<String, String>,
    /// A question's picks and its Other text (by ask id, question index).
    pub ask_picks: HashMap<(String, usize), (HashSet<usize>, String)>,
    /// Picking part of an answer / the terminal to add to the message (⌘L).
    pub quote: Option<quote::Quote>,
    /// The find bar (⌘F, `find.rs`).
    pub find: find::FindState,
    /// ▶ Run on shell code blocks in answers: (answer's log line, block number) → its run.
    runs: HashMap<(usize, usize), coderun::Run>,
}

/// When an answer's files were looked at, the text's length then, and the files that are there
/// (the path as the answer names it, the file).
type AnswerPics = (Instant, usize, Vec<(String, PathBuf)>);

/// The inspector's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Tab {
    #[default]
    Changes,
    Files,
    /// The chat's dev server (or any address) in a browser inside the window.
    Preview,
    /// Its branch on GitHub: pushed, the pull request, CI.
    Pr,
    Steps,
    Info,
}

/// The layout, the same for every chat — kept in egui's memory, which FoxLayers saves.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Prefs {
    /// The inspector is shown (⌘B).
    open: bool,
    tab: Tab,
    /// The terminal under the inspector's tabs is expanded.
    term_open: bool,
    /// Suggest the next message after a turn (Claude Haiku, `suggest.rs`).
    suggest: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            // closed: the conversation gets the room; it opens when the agent changes files
            open: false,
            tab: Tab::Changes,
            term_open: true,
            suggest: true,
        }
    }
}

/// Suggest the next message after a turn (the composer's ⚙; on by default).
pub fn suggest_on(ctx: &egui::Context) -> bool {
    prefs(ctx).suggest
}

pub(super) fn set_suggest(ctx: &egui::Context, on: bool) {
    let mut p = prefs(ctx);
    p.suggest = on;
    set_prefs(ctx, p);
}

fn prefs_id() -> egui::Id {
    // v2: the inspector starts closed (older saves had it open)
    egui::Id::unique("agent_workbench_prefs_v2")
}

fn prefs(ctx: &egui::Context) -> Prefs {
    ctx.data_mut(|d| d.get_persisted(prefs_id()))
        .unwrap_or_default()
}

fn set_prefs(ctx: &egui::Context, p: Prefs) {
    ctx.data_mut(|d| d.insert_persisted(prefs_id(), p));
}

/// Shown on a narrow window although it would hide itself (session only).
fn forced_id() -> egui::Id {
    egui::Id::unique("agent_workbench_forced")
}

/// Colours of the workbench (the approved mock-up's, from the theme's palette).
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub p: &'static Palette,
    /// Conversation and inspector content.
    pub bg: Color32,
    /// Inspector strip / footer, composer card, activity rows, pills.
    pub panel: Color32,
    /// Chips, small selects.
    pub raised: Color32,
    pub raised2: Color32,
    pub line: Color32,
    pub card_line: Color32,
    pub tray: Color32,
    pub you_fill: Color32,
    pub you_line: Color32,
    /// Border of accent pills.
    pub acc_line: Color32,
    pub run_fill: Color32,
    pub stop_fill: Color32,
    pub stop_text: Color32,
    pub stop_line: Color32,
    pub term_bg: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub(super) fn look(p: &'static Palette) -> Look {
    if p.dark {
        Look {
            p,
            bg: rgb(13, 16, 22),
            panel: rgb(18, 22, 31),
            raised: rgb(27, 33, 48),
            raised2: rgb(35, 42, 59),
            line: rgb(37, 44, 58),
            card_line: rgb(52, 64, 90),
            tray: rgb(24, 29, 41),
            // your messages: a neutral grey bubble, like Orca (blue read as a selection)
            you_fill: rgb(36, 39, 45),
            you_line: rgb(52, 56, 64),
            acc_line: rgb(42, 74, 133),
            run_fill: rgb(20, 33, 58),
            stop_fill: rgb(58, 27, 29),
            stop_text: rgb(255, 179, 173),
            stop_line: rgb(107, 43, 43),
            term_bg: rgb(10, 12, 17),
        }
    } else {
        Look {
            p,
            bg: rgb(252, 252, 254),
            panel: rgb(244, 246, 250),
            raised: rgb(234, 237, 243),
            raised2: rgb(222, 227, 236),
            line: rgb(220, 224, 232),
            card_line: rgb(190, 199, 214),
            tray: rgb(238, 241, 247),
            you_fill: rgb(240, 241, 244),
            you_line: rgb(222, 225, 231),
            acc_line: rgb(160, 188, 245),
            run_fill: rgb(232, 240, 255),
            stop_fill: rgb(253, 236, 236),
            stop_text: rgb(190, 40, 52),
            stop_line: rgb(240, 186, 190),
            term_bg: rgb(250, 250, 252),
        }
    }
}

/// What the drawing collected for after the frame (things that need `Agents`, or the app).
#[derive(Default)]
pub(super) struct Cx {
    pub out: Vec<TaskAction>,
    /// Restore the chat's copy to checkpoint n (asks first).
    pub restore: Option<usize>,
    pub workspace_for: Option<PathBuf>,
    pub fork: bool,
    pub fan: Option<Vec<String>>,
    pub retry: Option<(PathBuf, String, String, AgentKind)>,
    /// Inspector requests: show it, on this tab, with this file picked.
    pub show_tab: Option<Tab>,
    pub show_file: Option<String>,
    /// A page of the chat to show live in the Preview tab.
    pub preview_file: Option<String>,
    /// Pictures to show big (a click on one in the conversation).
    pub view: Option<crate::preview::Viewer>,
    pub toggle_inspector: bool,
    /// Group runs of this chat (1 of n · compare).
    pub group_size: usize,
    pub snippets: Vec<crate::prompts::Snippet>,
    /// Files of the chat's copy (the `@` menu), read only while it's open.
    pub files: Vec<String>,
    /// Tasks the `#` menu offers (set by the app, `set_task_picks`).
    pub tasks: std::sync::Arc<Vec<model::TaskPick>>,
    /// A dialog is on top (it takes pasted images, Esc …).
    pub modal: bool,
    /// The inspector is on screen.
    pub inspector: bool,
    /// Agent profiles (a sign-in card offers the sign-ins found with them).
    pub profiles: Vec<crate::prompts::Profile>,
    /// A sign-in card's button (`convo::signin_card`).
    pub signin: Option<SignInAct>,
    /// Drawn in the Dashboard's chat dialog (`Agents::task_peek`): no inspector — what would
    /// open it asks for the chat's own page instead (`full`).
    pub peek: bool,
    /// The dialog should give way to the chat's page (its inspector was asked for).
    pub full: bool,
}

/// What a sign-in card asks for.
pub(super) enum SignInAct {
    /// The Sign in window, for this chat's settings.
    Open,
    /// Run the agent with a sign-in that's already on this computer.
    Use(crate::agents::signin::Found),
    /// Send the message that failed again.
    Retry,
}

impl Cx {
    pub fn notify(&mut self, e: String) {
        self.out.push(TaskAction::Notify(e, false));
    }

    /// Show `tab` (opening the inspector).
    pub fn show(&mut self, tab: Tab) {
        self.show_tab = Some(tab);
    }
}

fn task_picks_id() -> egui::Id {
    egui::Id::unique("agent_wb_task_picks")
}

fn chat_git_id() -> egui::Id {
    egui::Id::unique("agent_wb_chat_git")
}

/// The app, before a chat page is drawn: its branch on GitHub (the PR & CI tab).
pub fn set_chat_git(ctx: &egui::Context, g: model::ChatGit) {
    ctx.data_mut(|d| d.insert_temp(chat_git_id(), g));
}

pub(super) fn chat_git(ctx: &egui::Context) -> model::ChatGit {
    ctx.data(|d| d.get_temp(chat_git_id())).unwrap_or_default()
}

/// The app, before a chat page is drawn: the tasks `#` in its message box offers.
pub fn set_task_picks(ctx: &egui::Context, picks: Vec<model::TaskPick>) {
    ctx.data_mut(|d| d.insert_temp(task_picks_id(), std::sync::Arc::new(picks)));
}

/// The composer's text field (focus, Esc).
pub(super) fn input_id(task: u64) -> egui::Id {
    egui::Id::unique(("agent_wb_input", task))
}

/// `Agents::task_view` (`peek` = `Agents::task_peek`, the Dashboard's dialog). The flag in the
/// answer: the chat's page was asked for (only in `peek`).
pub(super) fn task_view(
    a: &mut Agents,
    ui: &mut egui::Ui,
    id: u64,
    peek: bool,
) -> (Vec<TaskAction>, bool) {
    let mut cx = Cx {
        modal: a.new_task.is_some() || a.restore_ask.is_some(),
        peek,
        ..Default::default()
    };
    cx.profiles = a.profiles.clone();
    // `/login` and the agent's commands first, then the snippets
    let kind = a.tasks.iter().find(|t| t.id == id).map(|t| t.kind);
    cx.snippets = kind
        .map(crate::agents::signin::commands)
        .unwrap_or_default()
        .into_iter()
        .map(|(c, _)| crate::prompts::Snippet {
            name: c.to_string(),
            text: c.to_string(),
        })
        .collect();
    cx.snippets.push(crate::prompts::Snippet {
        name: "/btw".into(),
        text: "/btw ".into(),
    });
    cx.snippets.extend(crate::prompts::builtin());
    cx.snippets.extend(a.snippets.iter().cloned());
    // the `@` menu needs the copy's files (cached a few seconds)
    let wants_files = a.tasks.iter().find(|t| t.id == id).and_then(|t| {
        (t.worktree_ready && model::trailing(&t.input, '@').is_some()).then(|| t.worktree.clone())
    });
    if let Some(wt) = wants_files {
        cx.files = a.files_of(&wt);
    }
    cx.tasks = ui
        .ctx()
        .data(|d| d.get_temp(task_picks_id()))
        .unwrap_or_default();
    cx.group_size = a
        .tasks
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.group)
        .map(|g| a.tasks.iter().filter(|x| x.group == Some(g)).count())
        .unwrap_or(0);
    let Some(t) = a.tasks.iter_mut().find(|t| t.id == id) else {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new("This agent chat was removed.").weak())
            });
        });
        return (Vec::new(), false);
    };
    draw(ui, t, &mut cx);
    let full = cx.full;
    (after(a, id, cx), full)
}

fn draw(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx) {
    let ctx = ui.ctx().clone();
    let p = pal(ui);
    let lk = look(p);
    let running = t.runner.is_some();
    if running || t.creating.is_some() || t.x.testing.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    let mut pr = prefs(&ctx);
    // the agent changed its first files while you watch: the inspector opens on them
    let changed = t.review.count().unwrap_or(t.changes.0);
    if t.x.wb.seen_changes == Some(0) && changed > 0 && !pr.open && !cx.peek {
        pr.open = true;
        pr.tab = Tab::Changes;
    }
    t.x.wb.seen_changes = Some(changed);

    // something asked for a tab (Home → View diff, Run tests, a demo): the inspector shows it
    let main_terminal_default = if t.mode == StartMode::Terminal {
        Pane::Terminal
    } else {
        Pane::Chat
    };
    match t.pane {
        Pane::Changes => cx.show(Tab::Changes),
        Pane::Files => cx.show(Tab::Files),
        Pane::Preview => cx.show(Tab::Preview),
        Pane::Pr => cx.show(Tab::Pr),
        _ => {}
    }
    if matches!(
        t.pane,
        Pane::Changes | Pane::Files | Pane::Preview | Pane::Pr
    ) {
        t.pane = main_terminal_default;
    }
    if std::mem::take(&mut t.x.wb.reveal_term) {
        pr.term_open = true;
        if !t.run.is_empty() || t.mode == StartMode::Chat {
            pr.open = true;
            // the dialog has no terminal: the chat's page shows it
            cx.full |= cx.peek;
        }
    }

    // the markup editor takes the keys (Esc, ⌘Z) and pasted images while it's open
    cx.modal |= t.x.wb.markup.is_some();
    shortcuts(&ctx, ui.layer_id(), t, cx, running);

    let full = ui.available_rect_before_wrap();
    // the Dashboard's dialog never has the inspector (`reveal` opens the chat's page instead)
    let wide = !cx.peek && full.width() >= NARROW;
    let mut forced = ctx.data(|d| d.get_temp::<bool>(forced_id()).unwrap_or(false));
    if wide {
        forced = false;
    }
    let shown = if cx.peek {
        false
    } else if wide {
        pr.open
    } else {
        forced
    };
    cx.inspector = shown;
    let terminal_main = t.pane == Pane::Terminal;
    // the agent's own interface is a terminal: the chat's page has it, the dialog doesn't
    cx.full |= cx.peek && terminal_main;

    // ---- inspector (full height, right)
    if shown {
        let max = (full.width() - 360.0).max(300.0);
        egui::Panel::right("agent_wb_inspector")
            .resizable(true)
            .default_size(430.0)
            .size_range(300.0..=max)
            .frame(egui::Frame::new().fill(lk.panel))
            .show(ui, |ui| {
                inspector::show(ui, t, cx, &lk, &mut pr, !terminal_main, running);
            });
    }

    // ---- header, then the conversation + composer (or the terminal)
    header::show(ui, t, cx, &lk, shown);
    if terminal_main {
        egui::CentralPanel::default()
            .frame(theme::panel(lk.term_bg, 10, 6))
            .show(ui, |ui| main_terminal(ui, t, cx, &lk, running));
    } else {
        composer::show(ui, t, cx, &lk);
        convo::show(ui, t, cx, &lk);
    }

    // ---- a picture shown big over everything (its buttons ask for the inspector)
    if let Some(v) = cx.view.take() {
        t.x.wb.viewer = Some(v);
    }
    if let Some(s) = quote::window(&ctx, &mut t.x.wb.quote) {
        quote::append(&mut t.input, &s);
        t.x.wb.focus_input = true;
        if t.pane == Pane::Terminal {
            t.pane = Pane::Chat;
        }
    }
    match crate::preview::viewer(&ctx, &mut t.x.wb.viewer) {
        Some(crate::preview::ViewerOut::Files(f)) => cx.show_file = Some(f),
        Some(crate::preview::ViewerOut::Live(f)) => cx.preview_file = Some(f),
        Some(crate::preview::ViewerOut::MarkUp(f)) => super::markup::open_new(t, f),
        None => {}
    }
    super::markup::frame(&ctx, t);

    // ---- requests made while drawing
    if let Some(f) = cx.preview_file.take() {
        match preview::live_url(&t.worktree, &f) {
            Ok(url) => {
                if !crate::browser::supported() {
                    ctx.open_url(egui::OpenUrl::new_tab(url.clone()));
                }
                t.x.wb.preview.go(t.id, url);
                cx.show_tab = Some(Tab::Preview);
            }
            Err(e) => cx.notify(e),
        }
    }
    if let Some(tab) = cx.show_tab.take() {
        pr.tab = tab;
        reveal(&mut pr, &mut forced, wide, cx);
        match tab {
            Tab::Changes => t.review.invalidate(),
            Tab::Files => t.x.files.invalidate(),
            _ => {}
        }
        ctx.request_repaint();
    }
    if let Some(f) = cx.show_file.take() {
        let known = t.review.has_file(&f);
        if known {
            pr.tab = Tab::Changes;
            t.review.select(&f);
        } else {
            pr.tab = Tab::Files;
            let wt = t.worktree.clone();
            t.x.files.show_file(&wt, &f, &ctx);
        }
        reveal(&mut pr, &mut forced, wide, cx);
        ctx.request_repaint();
    }
    if std::mem::take(&mut cx.toggle_inspector) {
        if cx.peek {
            reveal(&mut pr, &mut forced, wide, cx);
        } else if wide {
            pr.open = !pr.open;
        } else {
            forced = !forced;
        }
    }
    ctx.data_mut(|d| d.insert_temp(forced_id(), forced));
    set_prefs(&ctx, pr);
}

/// Bring the inspector up: a wide page keeps it open (saved), a narrow one shows it for now.
/// The Dashboard's dialog has none — the chat's page opens on it instead.
fn reveal(pr: &mut Prefs, forced: &mut bool, wide: bool, cx: &mut Cx) {
    if cx.peek {
        pr.open = true;
        cx.full = true;
    } else if wide {
        pr.open = true;
    } else {
        *forced = true;
    }
}

/// The terminal as the main area (Terminal-mode chats, ⤢, Continue in …): the agent's own
/// interface, shells and the project's scripts, all in the agent's copy of the repository.
fn main_terminal(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look, running: bool) {
    let ctx = ui.ctx().clone();
    let p = lk.p;
    if !t.worktree_ready {
        ui.centered_and_justified(|ui| {
            if t.creating.is_some() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(
                        egui::RichText::new("Making the agent's copy of the repository…").weak(),
                    );
                });
            } else {
                ui.label(
                    egui::RichText::new(
                        "The agent's copy of the repository is created with the first message.",
                    )
                    .weak(),
                );
            }
        });
        return;
    }
    // a Terminal-mode chat starts its agent as soon as the copy exists
    if let Some(first) = t.launch.take() {
        if let Err(e) = t.open_agent_terminal(&ctx, Some(&first)) {
            cx.notify(e);
        }
    }
    if t.run.is_empty() {
        t.run.envs = t.envs.clone();
        if let Err(e) = t.run.start(&t.worktree, &ctx, "Shell", None) {
            ui.label(egui::RichText::new(format!("Could not open a terminal: {e}")).color(p.red));
            return;
        }
    }
    let resume = t.kind.can_resume() && t.session.is_some();
    let label = if resume {
        format!("▶ Continue in {}", t.kind.name())
    } else {
        format!("▶ Start {}", t.kind.name())
    };
    let can = t.exe_ok() && !running;
    let run = t.x.run_cmd.clone();
    let port = super::workspace::port_for(t.id);
    let chat_mode = t.mode == StartMode::Chat;
    use std::cell::Cell;
    let (agent, app, copy, back) = (
        Cell::new(false),
        Cell::new(false),
        Cell::new(false),
        Cell::new(false),
    );
    let dir = t.worktree.clone();
    t.run.ui_with(ui, &dir, true, &mut |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if chat_mode
            && button(ui, "⤡ Chat", Btn::Icon, true)
                .on_hover_text("Back to the chat (the terminal stays under the inspector)")
                .clicked()
        {
            back.set(true);
        }
        if button(ui, "Copy screen", Btn::Icon, true).clicked() {
            copy.set(true);
        }
        if button(ui, "▶ Run app", Btn::Icon, !run.trim().is_empty())
            .on_hover_text(format!("{run}\n(port for this chat: $FOXGIT_PORT = {port})"))
            .on_disabled_hover_text("Set the run command in ⋯ → Workspace setup")
            .clicked()
        {
            app.set(true);
        }
        if button(ui, &label, Btn::Icon, can)
            .on_hover_text(if running {
                "Wait until the chat run finishes (or stop it) — both would work on the same session"
            } else {
                "The agent's own full-screen interface, in its copy of the repository"
            })
            .clicked()
        {
            agent.set(true);
        }
    });
    if agent.get() {
        if let Err(e) = t.open_agent_terminal(&ctx, None) {
            cx.notify(e);
        }
    }
    if app.get() {
        t.run.envs = t.envs.clone();
        if let Err(e) = t.run.focus_or_start(&dir, &ctx, "App", &run) {
            cx.notify(e);
        }
    }
    if copy.get() {
        if let Some(text) = t.run.active_contents() {
            ctx.copy_text(text);
        }
    }
    if back.get() {
        t.pane = Pane::Chat;
    }
}

/// ⌘B inspector · ⌘L composer (with the text selected in the conversation / the Changes tab's
/// picked lines added) · ⌘F find · ⌘⌥1–6 tabs · Esc closes the find bar, else stops a running
/// turn (not in the Dashboard's dialog, where Esc closes the dialog).
fn shortcuts(ctx: &egui::Context, layer: egui::LayerId, t: &mut Task, cx: &mut Cx, running: bool) {
    use egui::{Key, Modifiers as M};
    // a dialog / a window of egui's own over the page (the quote picker, the picture viewer)
    // takes its keys — not the Dashboard's dialog this chat is drawn in (`layer`)
    let over = ctx
        .memory(|m| m.top_modal_layer())
        .is_some_and(|l| l != layer);
    if cx.modal || t.x.wb.quote.is_some() || over {
        return;
    }
    let (toggle, focus, tab) = ctx.input_mut(|i| {
        let tab = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
        ]
        .iter()
        .position(|k| i.consume_key(M::COMMAND | M::ALT, *k));
        (
            i.consume_key(M::COMMAND, Key::B),
            i.consume_key(M::COMMAND, Key::L),
            tab,
        )
    });
    if toggle {
        cx.toggle_inspector = true;
    }
    if focus {
        // text selected in the conversation goes in as a quote, lines picked in the Changes
        // tab as they are (⌘L = add to chat)
        if let Some(s) = crate::markdown::selected_text(ctx) {
            quote::append(&mut t.input, &quote::snippet(&s, false, ""));
            ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .clear_selection();
        }
        if let Some(s) = t.review.selection_text() {
            quote::append(&mut t.input, &s);
            t.review.clear_selection();
        }
        t.x.wb.focus_input = true;
        if t.pane == Pane::Terminal {
            t.pane = Pane::Chat;
        }
    }
    if let Some(k) = tab {
        cx.show(
            [
                Tab::Changes,
                Tab::Files,
                Tab::Preview,
                Tab::Pr,
                Tab::Steps,
                Tab::Info,
            ][k],
        );
    }
    // ⌘F finds in the chat; Esc closes its bar before it would stop anything
    if find::keys(ctx, t) {
        return;
    }
    // Esc: stop — unless a menu / popup / rename / another text field wants it, or it only
    // clears selected text (egui does that itself); in the Dashboard's dialog it closes that
    let selecting = crate::markdown::selected_text(ctx).is_some();
    if running && !cx.peek && !selecting && ctx.input(|i| i.key_pressed(Key::Escape)) {
        let focused = ctx.memory(|m| m.focused());
        let free = focused.is_none() || focused == Some(input_id(t.id));
        let menu = composer::menu_open(ctx, t);
        if free && !menu && t.renaming.is_none() && !egui::Popup::is_any_open(ctx) {
            t.stop();
            t.queue.clear();
        }
    }
}

/// A screenshot for this chat's message box is being taken (another app has the keyboard
/// meanwhile — the floating chat window doesn't close for that).
pub fn taking_shot(ctx: &egui::Context, task: u64) -> bool {
    crate::agents::attach::shot_busy(ctx, composer::shot_id(task))
}

/// What needs `Agents` again, after the task was drawn.
fn after(a: &mut Agents, id: u64, mut cx: Cx) -> Vec<TaskAction> {
    if let Some(act) = cx.signin.take() {
        let ctx = a.ctx.clone();
        let kind = a.tasks.iter().find(|t| t.id == id).map(|t| t.kind);
        match (act, kind) {
            (SignInAct::Open, Some(k)) => {
                if let Err(e) = a.open_signin(k, Some(id), None, &ctx) {
                    cx.notify(e);
                }
            }
            (SignInAct::Use(f), Some(k)) => a.use_signin(k, &f, Some(id), &ctx),
            (SignInAct::Retry, Some(_)) => a.after_sign_in(id, &ctx),
            (_, None) => {}
        }
    }
    if let Some(k) = cx.restore {
        a.restore_ask = Some((id, k));
    }
    if let Some(repo) = cx.workspace_for.take() {
        a.open_workspace_dialog(&repo);
    }
    if cx.fork {
        match a.fork(id) {
            Ok(new) => {
                a.opened = a
                    .tasks
                    .iter()
                    .find(|t| t.id == new)
                    .map(|t| (t.repo.clone(), new));
            }
            Err(e) => cx.notify(e),
        }
    }
    if let Some(steps) = cx.fan.take() {
        let n = a.fan_out(id, steps);
        cx.out.push(TaskAction::Notify(
            format!("Started {n} agents, one per step — they're side by side on the board"),
            true,
        ));
    }
    if let Some((repo, base, prompt, kind)) = cx.retry.take() {
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        a.last_kind = kind;
        a.last_mode = StartMode::Chat;
        a.open_new(&repo, &name, &base, &prompt);
    }
    cx.out
}

// ---------------------------------------------------------------------------
// Turn bookkeeping (called from `Agents::poll` / `steps.rs`)
// ---------------------------------------------------------------------------

impl Task {
    /// A turn begins: remember what the card at its end compares with.
    pub(in crate::agents) fn turn_begins(&mut self) {
        self.x.wb.turn_cost0 = self.cost;
        self.x.wb.last_act = None;
        // the last run's background tasks ended with it
        self.x.bg.clear();
    }

    /// The summary card after a headless turn.
    pub(in crate::agents) fn turn_ends(&mut self, ok: bool) {
        let from = model::turn_start(&self.log).unwrap_or(0);
        let outcome = if self.status == Status::Stopped {
            Outcome::Stopped
        } else if ok {
            Outcome::Done
        } else {
            Outcome::Failed
        };
        // Stop already said "Stopped." — the card says it with the details
        if outcome == Outcome::Stopped
            && self
                .log
                .last()
                .is_some_and(|l| l.role == Role::Info && l.text == "Stopped.")
        {
            self.log.pop();
        }
        let stats = TurnStats {
            outcome,
            files: model::turn_files(&self.log, from).len(),
            secs: self.started.map(|s| s.elapsed().as_secs()).unwrap_or(0),
            cost: (self.cost - self.x.wb.turn_cost0).max(0.0),
            tests: None,
        };
        // the page in Preview shows what the turn changed (a dev server that hot-reloads
        // already does; this catches the rest)
        // (a page of the chat's own, served live, reloads by itself)
        let url = &self.x.wb.preview.url;
        if stats.files > 0 && !url.is_empty() && crate::liveserve::file_of(url).is_none() {
            crate::browser::command(self.id, crate::browser::Cmd::Reload);
            self.x.wb.preview.note = Some((
                format!(
                    "Reloaded — the agent changed {}",
                    model::plural(stats.files, "file")
                ),
                Instant::now(),
            ));
        }
        let text = stats.text();
        self.push_meta(Role::Info, text, Meta::Turn(stats));
    }

    /// Auto-test's result goes onto the last turn card.
    pub(in crate::agents) fn turn_tested(&mut self, ok: bool, output: &str) {
        let Some(l) = self
            .log
            .iter_mut()
            .rev()
            .find(|l| matches!(l.meta, Some(Meta::Turn(_))))
        else {
            return;
        };
        if let Some(Meta::Turn(s)) = &mut l.meta {
            s.tests = Some(model::Tests {
                ok,
                passed: if ok {
                    model::tests_passed(output)
                } else {
                    None
                },
            });
            l.text = s.text();
        }
    }

    /// Send (or queue) a message and note how it was sent over it ("step 2 of 4 · …").
    pub(in crate::agents) fn say_via(&mut self, msg: String, via: String, ctx: &egui::Context) {
        let before = self.log.len();
        self.say(msg, ctx);
        if self.log.len() > before {
            if let Some(l) = self.log.last_mut().filter(|l| l.role == Role::You) {
                l.meta = Some(Meta::Via(via));
            }
        }
    }

    pub(in crate::agents) fn push_meta(&mut self, role: Role, text: String, meta: Meta) {
        self.push(role, text);
        if let Some(l) = self.log.last_mut() {
            l.meta = Some(meta);
        }
    }

    /// Push & PR is possible (the repository has a remote) — looked up every few seconds.
    pub(super) fn has_remote(&mut self) -> bool {
        let fresh = self
            .x
            .wb
            .remote
            .is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(10));
        if !fresh {
            let yes = git2::Repository::open(&self.repo)
                .ok()
                .and_then(|r| r.remotes().ok().map(|n| !n.is_empty()))
                .unwrap_or(false);
            self.x.wb.remote = Some((Instant::now(), yes));
        }
        self.x.wb.remote.is_some_and(|(_, y)| y)
    }

    /// The agent program can be started (`Task::exe`, which may search the PATH) — looked up
    /// every few seconds, not every frame.
    pub(super) fn exe_ok(&mut self) -> bool {
        let fresh = self
            .x
            .wb
            .exe_ok
            .is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(5));
        if !fresh {
            self.x.wb.exe_ok = Some((Instant::now(), self.exe().is_some()));
        }
        self.x.wb.exe_ok.is_some_and(|(_, y)| y)
    }

    /// Commit the agent's work and push it onto the chat's target branch (a pull request's).
    pub(super) fn push_to_action(&self, target: super::PushTarget) -> TaskAction {
        TaskAction::PushTo {
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            message: format!(
                "{}\n\nDone with {} in FoxLayers.\n",
                self.title,
                self.kind.name()
            ),
            commit_first: self.uncommitted() > 0,
            target,
        }
    }

    /// The file the agent is editing right now (its Changes row says "● editing").
    pub(super) fn editing_now(&self) -> Option<String> {
        self.runner.as_ref()?;
        model::live(&self.log).editing
    }
}

impl Line {
    pub fn new(role: Role, text: String) -> Self {
        Line {
            role,
            text,
            meta: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Small painted widgets (the mock-up's pills, chips and buttons)
// ---------------------------------------------------------------------------

/// Kinds of [`button`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Btn {
    /// Filled accent (Send, Merge, Review & merge).
    Primary,
    /// Raised with a border (Push & PR).
    Plain,
    /// ■ Stop.
    Stop,
    /// The composer's small selects (model, ⚙).
    Sel,
    /// Icon only, background on hover.
    Icon,
}

/// A text run with its colour, for buttons and chips made of several pieces.
pub(super) type Parts<'a> = &'a [(&'a str, Color32)];

fn job(parts: Parts, font: &FontId) -> egui::text::LayoutJob {
    let mut j = egui::text::LayoutJob::default();
    for (s, c) in parts {
        j.append(s, 0.0, egui::TextFormat::simple(font.clone(), *c));
    }
    j
}

/// Which way a painted caret points.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Caret {
    Down,
    Right,
    Up,
}

/// A small filled triangle (▾ ▸ ▴ drawn as shapes: the glyphs come from whatever system font
/// covers them first and their size varies).
pub(super) fn paint_caret(painter: &egui::Painter, c: egui::Pos2, dir: Caret, color: Color32) {
    let (w, h) = (4.0, 2.6);
    let pts = match dir {
        Caret::Down => vec![c + vec2(-w, -h), c + vec2(w, -h), c + vec2(0.0, h)],
        Caret::Up => vec![c + vec2(-w, h), c + vec2(w, h), c + vec2(0.0, -h)],
        Caret::Right => vec![c + vec2(-h, -w), c + vec2(-h, w), c + vec2(h, 0.0)],
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// A trailing " ▾" / " ▸" (or a lone "▾" / "▴") of a label becomes a painted caret.
fn caret_of(text: &str) -> (&str, Option<Caret>) {
    for (glyph, dir) in [("▾", Caret::Down), ("▸", Caret::Right), ("▴", Caret::Up)] {
        if let Some(rest) = text.strip_suffix(glyph) {
            return (rest.trim_end(), Some(dir));
        }
    }
    (text, None)
}

/// A painted button of `parts` (each with its colour).
pub(super) fn button_parts(ui: &mut egui::Ui, parts: Parts, kind: Btn, enabled: bool) -> Response {
    let lk = look(pal(ui));
    let p = lk.p;
    let (font, pad, radius) = match kind {
        Btn::Sel => (FontId::proportional(11.5), vec2(8.0, 3.0), 7.0),
        Btn::Icon => (FontId::proportional(13.0), vec2(6.0, 3.0), 6.0),
        _ => (FontId::proportional(12.5), vec2(12.0, 6.0), 8.0),
    };
    // a trailing ▾ / ▸ is painted (see `paint_caret`)
    let mut owned: Vec<(&str, Color32)> = parts.to_vec();
    let mut caret = None;
    if let Some(last) = owned.last_mut() {
        let (rest, c) = caret_of(last.0);
        last.0 = rest;
        caret = c.map(|c| (c, last.1));
    }
    let g = ui.painter().layout_job(job(&owned, &font));
    let text_w = g.size().x;
    let caret_w = match caret {
        Some(_) if text_w > 0.0 => 13.0,
        Some(_) => 9.0,
        None => 0.0,
    };
    let size = vec2(
        text_w + caret_w + pad.x * 2.0,
        (g.size().y + pad.y * 2.0).max(20.0),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let hot = enabled && resp.hovered();
        let (fill, stroke) = match kind {
            Btn::Primary => (if hot { p.accent_hover } else { p.accent }, Stroke::NONE),
            Btn::Plain => (
                if hot { lk.raised2 } else { lk.raised },
                Stroke::new(1.0, lk.line),
            ),
            Btn::Stop => (
                if hot {
                    lk.stop_fill.gamma_multiply(1.3)
                } else {
                    lk.stop_fill
                },
                Stroke::new(1.0, lk.stop_line),
            ),
            Btn::Sel => (
                if hot { lk.raised2 } else { lk.raised },
                Stroke::new(1.0, lk.line),
            ),
            Btn::Icon => (
                if hot { lk.raised } else { Color32::TRANSPARENT },
                Stroke::NONE,
            ),
        };
        let painter = ui.painter();
        painter.rect(rect, radius, fill, stroke, egui::StrokeKind::Inside);
        let gy = rect.center().y - g.size().y / 2.0;
        painter.galley(pos2(rect.left() + pad.x, gy), g, p.text);
        if let Some((dir, c)) = caret {
            let x = rect.right() - pad.x - 4.5;
            paint_caret(painter, pos2(x, rect.center().y + 0.5), dir, c);
        }
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A painted button with one text.
pub(super) fn button(ui: &mut egui::Ui, text: &str, kind: Btn, enabled: bool) -> Response {
    let lk = look(pal(ui));
    let c = match kind {
        Btn::Primary => lk.p.on_accent,
        Btn::Stop => lk.stop_text,
        Btn::Icon => lk.p.subtext,
        _ => lk.p.text,
    };
    let c = if enabled { c } else { c.gamma_multiply(0.45) };
    button_parts(ui, &[(text, c)], kind, enabled)
}

/// A filled accent button with a ▾ part ("Review & merge ▾", "Merge into main ▾"): the click
/// on the text, and the click on ▾ (for a menu).
pub(super) fn split_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> (Response, Response) {
    let p = pal(ui);
    let font = FontId::proportional(12.5);
    let fg = if enabled {
        p.on_accent
    } else {
        p.on_accent.gamma_multiply(0.55)
    };
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), fg);
    let _ = font;
    let h = (g.size().y + 12.0).max(20.0);
    let (wm, wc) = (g.size().x + 24.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(vec2(wm + wc, h), Sense::hover());
    let main = Rect::from_min_size(rect.min, vec2(wm, h));
    let more = Rect::from_min_max(pos2(main.right(), rect.top()), rect.max);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let rm = ui.interact(main, ui.scope_id().with(("wb_split", text)), sense);
    let rc = ui.interact(
        more,
        ui.scope_id().with(("wb_split_more", text)),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = |hot: bool| if hot { p.accent_hover } else { p.accent };
        let fill_m = if enabled {
            fill(rm.hovered())
        } else {
            theme::alpha(p.accent, 0.55)
        };
        painter.rect_filled(
            main,
            egui::CornerRadius {
                nw: 8,
                sw: 8,
                ne: 0,
                se: 0,
            },
            fill_m,
        );
        painter.rect_filled(
            more,
            egui::CornerRadius {
                nw: 0,
                sw: 0,
                ne: 8,
                se: 8,
            },
            fill(rc.hovered()),
        );
        painter.line_segment(
            [
                pos2(more.left(), more.top() + 6.0),
                pos2(more.left(), more.bottom() - 6.0),
            ],
            Stroke::new(1.0, theme::alpha(p.on_accent, 0.35)),
        );
        painter.galley(
            pos2(main.left() + 12.0, main.center().y - g.size().y / 2.0),
            g,
            fg,
        );
        paint_caret(
            painter,
            more.center() + vec2(0.0, 0.5),
            Caret::Down,
            p.on_accent,
        );
    }
    (
        rm.on_hover_cursor(egui::CursorIcon::PointingHand),
        rc.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

/// Small clickable text with a painted caret after it ("edit ▾").
pub(super) fn text_caret(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    let (text, caret) = caret_of(text);
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), color);
    let w = g.size().x + if caret.is_some() { 12.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, g.size().y.max(16.0)), Sense::click());
    let c = if resp.hovered() { pal(ui).text } else { color };
    let gw = g.size().x;
    ui.painter()
        .galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, c);
    if let Some(dir) = caret {
        paint_caret(
            ui.painter(),
            pos2(rect.left() + gw + 7.0, rect.center().y + 0.5),
            dir,
            c,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A rounded pill (header) — clickable.
pub(super) fn pill(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    fill: Color32,
    line: Color32,
) -> Response {
    let font = FontId::proportional(11.5);
    let g = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let size = vec2(g.size().x + 16.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            10.0,
            fill,
            Stroke::new(1.0, line),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0),
            g,
            fg,
        );
    }
    resp
}

/// A small monospace chip (file names, commands) made of coloured parts.
pub(super) fn chip(ui: &mut egui::Ui, parts: Parts, lk: &Look) -> Response {
    let font = FontId::monospace(11.0);
    let g = ui.painter().layout_job(job(parts, &font));
    let size = vec2(g.size().x + 12.0, g.size().y + 3.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if resp.hovered() {
            lk.raised2
        } else {
            lk.raised
        };
        painter.rect(
            rect,
            5.0,
            fill,
            Stroke::new(1.0, lk.line),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0),
            g,
            lk.p.text,
        );
    }
    resp
}

/// A small segmented control ("Chat | Plan"). Returns the new index when it changed.
pub(super) fn segmented(ui: &mut egui::Ui, opts: &[&str], on: usize, lk: &Look) -> Option<usize> {
    let font = FontId::proportional(11.5);
    let gs: Vec<_> = opts
        .iter()
        .map(|o| {
            ui.painter()
                .layout_no_wrap(o.to_string(), font.clone(), Color32::PLACEHOLDER)
        })
        .collect();
    let w: f32 = gs.iter().map(|g| g.size().x + 16.0).sum();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        7.0,
        Color32::TRANSPARENT,
        Stroke::new(1.0, lk.line),
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left();
    let mut picked = None;
    for (i, g) in gs.into_iter().enumerate() {
        let seg = Rect::from_min_size(pos2(x, rect.top()), vec2(g.size().x + 16.0, rect.height()));
        let r = ui.interact(seg, ui.scope_id().with(("wb_seg", i)), Sense::click());
        if i == on {
            painter.rect_filled(seg.shrink(1.0), 6.0, lk.raised2);
        } else if r.hovered() {
            painter.rect_filled(seg.shrink(1.0), 6.0, lk.raised);
        }
        let c = if i == on {
            lk.p.text_strong
        } else {
            lk.p.subtext
        };
        painter.galley(
            pos2(seg.left() + 8.0, seg.center().y - g.size().y / 2.0),
            g,
            c,
        );
        if r.clicked() && i != on {
            picked = Some(i);
        }
        x = seg.right();
    }
    picked
}

/// Width a painted button of `text` takes (to lay out rows that end with buttons).
pub(super) fn button_width(ui: &egui::Ui, text: &str, kind: Btn) -> f32 {
    let (size, pad) = match kind {
        Btn::Sel => (11.5, 8.0),
        Btn::Icon => (13.0, 6.0),
        _ => (12.5, 12.0),
    };
    ui.painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
        + pad * 2.0
}

/// Dev only: the workbench demos (`FOXGIT_DEMO=agentsfake:workbench|review` …).
#[cfg(debug_assertions)]
pub(super) mod demo;

#[cfg(test)]
mod tests {
    use super::super::{Extra, Msg, Runner};
    use super::*;
    use std::collections::VecDeque;

    /// A chat whose turn "runs" (a runner nobody feeds: no agent process, messages queue).
    fn running_chat(ctx: &egui::Context) -> (Agents, u64) {
        let mut a = Agents::new(
            ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        std::mem::forget(tx);
        let t = Task {
            id: 1,
            kind: AgentKind::Claude,
            title: "Add pagination".into(),
            repo: PathBuf::new(),
            worktree: PathBuf::from("/nonexistent/foxgit-wb-test"),
            branch: "agent/x".into(),
            base: "main".into(),
            run_commands: true,
            status: Status::Running,
            session: None,
            log: vec![
                Line::new(Role::You, "Add pagination".into()),
                Line::new(Role::Tool, "Read src/orders.rs".into()),
                Line::new(Role::Tool, "Edit src/orders.rs".into()),
            ],
            cost: 0.0,
            changes: (0, 0),
            worktree_ready: false,
            queue: VecDeque::new(),
            input: String::new(),
            started: Some(Instant::now()),
            runner: Some(Runner {
                io: None,
                rx,
                child: std::sync::Arc::new(std::sync::Mutex::new(None)),
                got_result: false,
                idle_since: None,
            }),
            pane: Pane::Chat,
            run: crate::runner::RunPanel::embedded(Vec::new()),
            model: String::new(),
            plan: false,
            profile: None,
            envs: Vec::new(),
            group: None,
            review: Default::default(),
            renaming: None,
            mode: StartMode::Chat,
            launch: None,
            creating: None,
            x: Extra::default(),
        };
        a.tasks.push(t);
        (a, 1)
    }

    fn frame(ctx: &egui::Context, a: &mut Agents, id: u64, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 760.0))),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            let _ = a.task_view(ui, id);
        });
        out.drop_without_applying_deltas();
    }

    fn key(k: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Every state and tab draws, wide and narrow, without a repository behind it.
    #[test]
    fn every_state_and_tab_draws() {
        let ctx = egui::Context::default();
        let (mut a, id) = running_chat(&ctx);
        let card = TurnStats {
            files: 1,
            secs: 64,
            cost: 0.16,
            tests: Some(model::Tests {
                ok: true,
                passed: Some(10),
            }),
            ..Default::default()
        };
        {
            let t = &mut a.tasks[0];
            let mut l = Line::new(Role::Info, card.text());
            l.meta = Some(Meta::Turn(card));
            t.log.push(Line::new(
                Role::Agent,
                "Done:\n\n```rust\nfn a() {}\n```".into(),
            ));
            t.log.push(l);
            t.log.push(Line::new(Role::Error, "boom".into()));
            t.x.steps.todo = vec!["next".into()];
        }
        for w in [1300.0, 700.0] {
            for tab in [Tab::Changes, Tab::Files, Tab::Steps, Tab::Info] {
                set_prefs(
                    &ctx,
                    Prefs {
                        tab,
                        ..Prefs::default()
                    },
                );
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 760.0))),
                    ..Default::default()
                };
                let out = ctx.run_ui(input, |ui| {
                    let _ = a.task_view(ui, id);
                });
                out.drop_without_applying_deltas();
            }
        }
        // finished with changes → Review & merge; a terminal chat → its terminal (no copy yet)
        let t = &mut a.tasks[0];
        t.runner = None;
        t.status = Status::Idle;
        t.changes = (2, 1);
        frame(&ctx, &mut a, id, vec![]);
        let t = &mut a.tasks[0];
        t.mode = StartMode::Terminal;
        t.pane = Pane::Terminal;
        frame(&ctx, &mut a, id, vec![]);
        assert!(a.tasks[0].run.is_empty(), "no shell before its copy exists");
        // a removed chat
        frame(&ctx, &mut a, 99, vec![]);
    }

    /// Real frames with real key events: ⌘L, the `/` and `@` menus, Enter queues while the
    /// agent works, Esc closes a menu before it stops anything, ⌘B / ⌘⌥5, Esc stops.
    #[test]
    fn composer_menus_queue_and_shortcuts_drive_a_real_frame() {
        let ctx = egui::Context::default();
        let (mut a, id) = running_chat(&ctx);
        let input = |a: &Agents| a.tasks[0].input.clone();
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::L, egui::Modifiers::COMMAND)],
        );
        frame(&ctx, &mut a, id, vec![]);
        assert!(
            ctx.memory(|m| m.has_focus(input_id(id))),
            "⌘L focuses the composer"
        );
        // "/" opens the snippets; Enter puts the highlighted one in
        frame(&ctx, &mut a, id, vec![egui::Event::Text("/runfix".into())]);
        assert_eq!(input(&a), "/runfix");
        assert!(composer::menu_open(&ctx, &a.tasks[0]), "the snippet menu");
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        frame(&ctx, &mut a, id, vec![]);
        assert!(
            input(&a).starts_with("Run the project's test suite"),
            "{}",
            input(&a)
        );
        // Esc with a menu open closes it and doesn't stop the agent
        frame(&ctx, &mut a, id, vec![egui::Event::Text(" @".into())]);
        assert!(composer::menu_open(&ctx, &a.tasks[0]), "the file menu");
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(a.tasks[0].runner.is_some() && a.tasks[0].status == Status::Running);
        assert!(!composer::menu_open(&ctx, &a.tasks[0]));
        // Enter sends — while the agent works the message is queued
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::L, egui::Modifiers::COMMAND)],
        );
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        let t = &a.tasks[0];
        assert_eq!(t.queue.len(), 1, "queued behind the running turn");
        assert!(t.input.is_empty());
        assert!(t.log.last().unwrap().text.contains("(queued"));
        // the inspector starts closed; ⌘B shows it, ⌘B hides it, ⌘⌥5 shows it on Steps
        assert!(
            !prefs(&ctx).open,
            "closed until asked for (or files change)"
        );
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::B, egui::Modifiers::COMMAND)],
        );
        assert!(prefs(&ctx).open, "⌘B shows it");
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::B, egui::Modifiers::COMMAND)],
        );
        assert!(!prefs(&ctx).open, "⌘B hides it");
        let cmd_alt = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        frame(&ctx, &mut a, id, vec![key(egui::Key::Num5, cmd_alt)]);
        assert!(prefs(&ctx).open && prefs(&ctx).tab == Tab::Steps);
        // Esc with nothing focused stops the turn and drops the queue
        ctx.memory_mut(|m| m.surrender_focus(input_id(id)));
        frame(
            &ctx,
            &mut a,
            id,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        let t = &a.tasks[0];
        assert_eq!(t.status, Status::Stopped);
        assert!(t.queue.is_empty());
    }
}
