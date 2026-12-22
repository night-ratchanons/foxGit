//! Application state, background jobs, toolbar, tabs and dialogs.

use crate::account::{GitHub, RemoteEvent};
use crate::agents;
use crate::askpass::{self, AskRequest};
use crate::git::{self, CommitInfo, DiffTarget, FileChange, FileDiff, Op, Refs, Repo, WorkStatus};
use crate::github;
use crate::graph::GraphRow;
use crate::hub;
use crate::tabs::{self, LauncherEvent, LauncherMode, LauncherState, Project, TabEvent, TabInfo};
use crate::theme;
use crate::update::{self, Release};
use crate::views;
use eframe::egui;
use egui::{Color32, RichText};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

mod branchwf;
mod browse_compare;
mod chatsearch;
mod chrome;
mod commands;
mod dashboard;
mod floating;
mod homepage;
mod newchat;
mod popover;
mod remote;
mod settings;
mod sidebar;
mod workcopy;

pub const DEFAULT_COMMIT_LIMIT: usize = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    FileStatus,
    History,
    /// AI agent chats (the open chat is `RepoTab::agent_chat`).
    Agents,
    /// Pull requests and issues of the GitHub remote.
    GitHub,
    /// Find in files.
    Search,
    /// Code → Files: the project's folder as a tree + preview.
    Files,
    /// The project's tasks (ClickUp / GitHub / Linear).
    Tasks,
    /// New chat: a big message box, what's going on in the project, its tasks.
    NewChat,
}

type HistoryResult = Result<(Vec<CommitInfo>, Vec<GraphRow>), String>;

/// One open repository (one tab).
pub struct RepoTab {
    pub id: u64,
    pub repo: Repo,
    pub path: PathBuf,
    pub name: String,
    pub view: View,
    /// The agent chat shown in the Agents view.
    pub agent_chat: Option<u64>,

    pub commits: Vec<CommitInfo>,
    pub graph: Vec<GraphRow>,
    pub graph_lanes: usize,
    pub commit_limit: usize,
    pub history_rx: Option<Receiver<HistoryResult>>,

    pub refs: Refs,
    pub status: WorkStatus,

    pub selected_commit: Option<git2::Oid>,
    pub commit_files: Vec<FileChange>,
    pub diff_target: Option<DiffTarget>,
    pub diff: Option<Result<FileDiff, String>>,
    pub context_lines: u32,
    /// Selected diff lines (indices into the current FileDiff) for line staging.
    pub line_sel: std::collections::BTreeSet<usize>,
    pub sel_anchor: Option<usize>,
    pub sel_dragging: bool,
    pub last_fetch: Option<Instant>,

    pub search: String,
    pub filtered: Option<Vec<usize>>,
    pub scroll_to_selected: bool,
    /// Rows of the history list visible last frame (for keyboard navigation scrolling).
    pub history_range: (usize, usize),

    pub commit_msg: String,
    /// The git jobs of this project running or waiting now (their titles, running first) —
    /// set by the app each frame, so buttons can say "Pushing…".
    pub jobs: Vec<String>,
    pub amend: bool,
    pub push_after_commit: bool,

    pub load_error: Option<String>,
    /// CI checks of the selected commit, filled in by the app from GitHub (`None` = loading).
    pub ci: Option<(git2::Oid, Option<Vec<crate::github::Check>>)>,
    /// Conflict radar: your files that open pull requests change too.
    pub radar: Vec<crate::radar::Hit>,
    /// Files of the branch's own commits, for the radar (computed once per HEAD).
    radar_branch: Option<(Option<git2::Oid>, Vec<String>)>,
    /// File watcher (active tab only).
    watch: Option<crate::watch::Watcher>,
    /// Team rules from `.foxgit.yml` (`Err` = the file is broken).
    pub team: Option<Result<crate::teamcfg::TeamConfig, String>>,
    /// Several files picked in the Staged (true) or Unstaged list (⌘/Shift-click).
    pub file_sel: (bool, std::collections::BTreeSet<String>),
    pub file_anchor: Option<(bool, usize)>,
    /// The conflicted file open in File Status, with the sides picked so far.
    pub conflict: Option<crate::conflict::State>,
    /// Terminals running the project's scripts (docked at the bottom).
    pub run: crate::runner::RunPanel,
    /// An AI commit message being written for the staged changes.
    pub ai_msg: Option<Receiver<Result<String, String>>>,
    /// Find in files (Search mode).
    pub find: crate::search::Search,
    /// Quick-edit window for a working-copy file.
    pub edit: Option<crate::editor::EditState>,
    /// Submodules / Git LFS / sparse + shallow state and windows (repotools.rs).
    pub tools: crate::repotools::TabTools,
    /// Stash view, commit box extras (`crate::wc`).
    pub wc: crate::wc::TabState,
    /// Several commits picked in the History list (⌘/Shift-click), in click order.
    pub commit_sel: Vec<git2::Oid>,
    pub commit_anchor: Option<git2::Oid>,
    /// Quick history edits: editable line, message editor, commit drag & drop.
    pub rewrite: crate::rewrite::TabState,
    /// Absorb window (staged hunks → the commits that last touched them).
    pub absorb: Option<crate::absorb::Absorb>,
    /// Bisect session (read from .git) + its Run command… window.
    pub bisect: crate::bisect::Bisect,
    /// History filters and branch visibility (hide / solo / pin, author, date, path).
    pub hist: crate::histfilter::Filter,
    /// Verified commit signatures (seals in the commit list).
    pub sigs: crate::signing::SigCache,
    /// Code → Files (tree + preview of the project's folder).
    pub files: crate::agents::overview::Files,
}

impl RepoTab {
    fn open(id: u64, path: &Path, limit: usize) -> Result<Self, String> {
        let repo = Repo::open(path)?;
        let path = repo.workdir.clone();
        let name = repo.name();
        let hist = crate::histfilter::Filter::for_repo(&path);
        let mut tab = RepoTab {
            id,
            repo,
            path,
            name,
            view: View::History,
            agent_chat: None,
            commits: Vec::new(),
            graph: Vec::new(),
            graph_lanes: 1,
            commit_limit: limit,
            history_rx: None,
            refs: Refs::default(),
            status: WorkStatus::default(),
            selected_commit: None,
            commit_files: Vec::new(),
            diff_target: None,
            diff: None,
            context_lines: 3,
            line_sel: Default::default(),
            sel_anchor: None,
            sel_dragging: false,
            last_fetch: None,
            search: String::new(),
            filtered: None,
            scroll_to_selected: false,
            history_range: (0, 0),
            commit_msg: String::new(),
            jobs: Vec::new(),
            amend: false,
            push_after_commit: false,
            load_error: None,
            ci: None,
            radar: Vec::new(),
            radar_branch: None,
            watch: None,
            team: None,
            file_sel: (false, std::collections::BTreeSet::new()),
            file_anchor: None,
            conflict: None,
            run: Default::default(),
            ai_msg: None,
            find: Default::default(),
            edit: None,
            tools: Default::default(),
            wc: Default::default(),
            commit_sel: Vec::new(),
            commit_anchor: None,
            rewrite: Default::default(),
            absorb: None,
            bisect: Default::default(),
            hist,
            sigs: Default::default(),
            files: Default::default(),
        };
        tab.reload_fast();
        tab.start_history_load(None);
        if !tab.status.is_clean() {
            tab.view = View::FileStatus;
        }
        Ok(tab)
    }

    /// Refresh refs + working copy status + current diff (cheap, synchronous).
    /// The team config, when the repository has a valid one.
    pub fn team(&self) -> Option<&crate::teamcfg::TeamConfig> {
        self.team.as_ref().and_then(|t| t.as_ref().ok())
    }

    pub fn reload_fast(&mut self) {
        self.load_error = None;
        self.team = crate::teamcfg::load(&self.path);
        match self.repo.refs() {
            Ok(r) => self.refs = r,
            Err(e) => self.load_error = Some(e),
        }
        match self.repo.status() {
            Ok(s) => self.status = s,
            Err(e) => self.load_error = Some(e),
        }
        self.tools.refresh(&self.path);
        // Drop a working-copy selection that no longer exists.
        let still_there = match &self.diff_target {
            Some(DiffTarget::Staged { path }) => self.status.staged.iter().any(|f| &f.path == path),
            Some(DiffTarget::Unstaged { path }) => {
                self.status.unstaged.iter().any(|f| &f.path == path)
            }
            _ => true,
        };
        if !still_there {
            // Same file may have moved between staged and unstaged.
            let path = match &self.diff_target {
                Some(DiffTarget::Staged { path }) | Some(DiffTarget::Unstaged { path }) => {
                    path.clone()
                }
                _ => String::new(),
            };
            self.diff_target = if self.status.unstaged.iter().any(|f| f.path == path) {
                Some(DiffTarget::Unstaged { path })
            } else if self.status.staged.iter().any(|f| f.path == path) {
                Some(DiffTarget::Staged { path })
            } else {
                None
            };
        }
        let before = (
            self.diff_target.clone(),
            self.diff.take(),
            self.line_sel.clone(),
        );
        self.reload_diff();
        // a refresh that changed nothing (window focus, watcher) keeps the picked lines
        if crate::partial::unchanged(&before.0, &before.1, &self.diff_target, &self.diff) {
            self.line_sel = before.2;
        }
        // forget the open conflicted file once it's resolved (picks survive other refreshes)
        if self
            .conflict
            .as_ref()
            .is_some_and(|c| !self.conflicted().contains(&c.path))
        {
            self.conflict = None;
        }
    }

    /// Conflicted paths in the working copy.
    pub fn conflicted(&self) -> Vec<String> {
        self.status
            .unstaged
            .iter()
            .chain(&self.status.staged)
            .filter(|f| f.kind == git::ChangeKind::Conflicted)
            .map(|f| f.path.clone())
            .collect()
    }

    /// Load history on a background thread (libgit2 topological walk can take a moment on big repos).
    pub fn start_history_load(&mut self, ctx: Option<&egui::Context>) {
        let (tx, rx) = channel();
        let path = self.path.clone();
        let limit = self.commit_limit;
        let ctx = ctx.cloned();
        let query = self.hist.query();
        std::thread::spawn(move || {
            let res = (|| {
                let repo = Repo::open(&path)?;
                crate::histfilter::load(&repo, &query, limit)
            })();
            let _ = tx.send(res);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.history_rx = Some(rx);
    }

    fn poll_history(&mut self) {
        let Some(rx) = &self.history_rx else { return };
        match rx.try_recv() {
            Ok(Ok((commits, rows))) => {
                self.graph_lanes = rows.iter().map(|r| r.width).max().unwrap_or(1).clamp(1, 24);
                self.commits = commits;
                self.graph = rows;
                self.history_rx = None;
                self.apply_filter();
                if let Some(sel) = self.selected_commit {
                    // a stash isn't in the history but stays selected while it exists
                    if !self.commits.iter().any(|c| c.oid == sel)
                        && !self.refs.stashes.iter().any(|s| s.oid == sel)
                    {
                        self.selected_commit = None;
                        self.commit_files.clear();
                        if matches!(self.diff_target, Some(DiffTarget::Commit { .. })) {
                            self.diff_target = None;
                            self.diff = None;
                        }
                    }
                }
            }
            Ok(Err(e)) => {
                self.load_error = Some(e);
                self.history_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.history_rx = None,
        }
    }

    pub fn is_loading(&self) -> bool {
        self.history_rx.is_some()
    }

    pub fn apply_filter(&mut self) {
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            self.filtered = None;
            return;
        }
        self.filtered = Some(
            self.commits
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    c.message.to_lowercase().contains(&q)
                        || c.author.to_lowercase().contains(&q)
                        || c.email.to_lowercase().contains(&q)
                        || c.oid.to_string().starts_with(&q)
                })
                .map(|(i, _)| i)
                .collect(),
        );
    }

    pub fn select_commit(&mut self, oid: git2::Oid) {
        self.selected_commit = Some(oid);
        self.commit_files = self.repo.commit_files(oid).unwrap_or_default();
        let first = self.commit_files.first().map(|f| f.path.clone());
        self.diff_target = first.map(|path| DiffTarget::Commit { oid, path });
        self.reload_diff();
    }

    pub fn select_diff(&mut self, target: DiffTarget) {
        if self.diff_target.as_ref() != Some(&target) {
            self.diff_target = Some(target);
            self.reload_diff();
        }
    }

    pub fn reload_diff(&mut self) {
        self.line_sel.clear();
        self.sel_anchor = None;
        self.sel_dragging = false;
        self.diff = self.diff_target.as_ref().map(|t| {
            let ws = crate::diffopts::get().ignore_ws;
            self.repo.diff_with(t, self.context_lines, ws)
        });
    }

    pub fn head_branch(&self) -> Option<&git::LocalBranch> {
        self.refs.locals.iter().find(|b| b.is_head)
    }

    pub fn commit_by_oid(&self, oid: git2::Oid) -> Option<&CommitInfo> {
        self.commits.iter().find(|c| c.oid == oid)
    }
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

pub enum JobKind {
    Op(Op),
    Clone {
        url: String,
        parent: PathBuf,
        name: String,
        opts: crate::sparse::CloneOpts,
    },
}

impl JobKind {
    fn title(&self) -> String {
        match self {
            JobKind::Op(op) => op.title(),
            JobKind::Clone { name, .. } => format!("Clone {name}"),
        }
    }
}

struct Job {
    tab_id: Option<u64>,
    dir: PathBuf,
    kind: JobKind,
    after: Option<AfterJob>,
}

/// Bookkeeping to do when a job succeeds.
#[derive(Clone)]
enum AfterJob {
    AgentMerged(u64),
    /// A chat's finish ran (`Op::AgentFinish`): mark it merged if `target` (the last branch
    /// it went onto) has the agent's branch now — also when only the push failed.
    AgentFinished {
        task: u64,
        repo: PathBuf,
        branch: String,
        target: Option<String>,
    },
    AgentDiscarded(u64),
    OpenUrl(String),
    /// The branch is pushed: now create its pull request.
    CreatePr(Box<hub::NewPr>),
    /// An agent's copy was put back to a checkpoint: tell the agent next time.
    AgentRestored(u64, String),
    /// Fetched: open New agent chat on an existing remote branch (repo, prompt, target).
    AgentOn(PathBuf, String, agents::PushTarget),
    /// Branch workflow follow-up (`branchui`).
    Branch(crate::branchui::After),
}

struct JobDone {
    tab_id: Option<u64>,
    title: String,
    ok: bool,
    text: String,
    open_after: Option<PathBuf>,
    /// The URL of a clone job (its row on the Remote page shows how it went).
    clone_url: Option<String>,
    after: Option<AfterJob>,
}

pub struct LogEntry {
    pub when: String,
    pub title: String,
    pub ok: bool,
    pub text: String,
    /// The project it ran in.
    pub repo: String,
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

pub enum Dialog {
    NewBranch {
        name: String,
        start: Option<String>,
        start_label: String,
        checkout: bool,
    },
    NewTag {
        name: String,
        commit: String,
    },
    Push {
        remote: String,
        /// Local branch to push.
        local: String,
        /// Branch on the remote (existing or new).
        remote_branch: String,
        set_upstream: bool,
        force: bool,
    },
    Pull {
        rebase: bool,
    },
    Clone {
        url: String,
        parent: String,
        name: String,
    },
    Confirm {
        title: String,
        text: String,
        op: Op,
        danger: bool,
    },
    /// Delete an agent's worktree + branch (and forget the chat).
    DiscardAgent {
        task: u64,
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
    },
    AddRemote {
        name: String,
        url: String,
        fetch: bool,
        /// Create a new repository on GitHub instead of typing a URL.
        github: bool,
        form: PublishForm,
    },
    EditRemote {
        original: String,
        name: String,
        url: String,
    },
}

/// "Create on GitHub" part of the Add remote dialog.
pub struct PublishForm {
    pub owner: String,
    pub repo: String,
    pub description: String,
    pub private: bool,
    /// Push the current branch once the remote is added.
    pub push: bool,
    pub branch: Option<String>,
    /// Waiting for GitHub (request tag).
    pub busy: Option<u64>,
    pub error: Option<String>,
}

/// A repository being created on GitHub for a tab.
struct PendingPublish {
    tag: u64,
    tab_id: u64,
    dir: PathBuf,
    remote: String,
    push_branch: Option<String>,
}

/// Things the UI asks the app to do (collected during a frame, applied afterwards).
pub enum Action {
    Run(Op),
    /// Commit everything: stage all, then this commit (through the guard, once it's staged).
    CommitAll(Op),
    Dialog(Dialog),
    Refresh,
    Notify(String, bool),
    /// Have Claude Code write the commit message from the staged diff.
    AiCommitMessage,
    LoadMore,
    /// Open the Add remote dialog for the active tab.
    AddRemote,
    /// Open the Edit remote dialog.
    EditRemote(String),
    /// Start a chat with an AI agent in the active repository.
    /// Open the New agent chat dialog, with an optional first message.
    NewAgentTask(String),
    /// The New chat page with this in its box (✨ Ask about it on a commit).
    AskInNewChat(String),
    /// The New chat page with this in its box, working right in the project's folder (a merge
    /// conflict is there, not in a copy).
    AskHere(String),
    /// Show a GitHub Actions run (and job) of the active repository in GitHub mode.
    OpenRun(u64, Option<u64>),
    /// Show a pull request of the active repository in GitHub mode.
    OpenPr(u64),
    /// Open the Clean up branches window for the active tab.
    CleanupBranches,
    /// Ask to undo the last thing (reflog / deleted branches).
    Undo,
    UndoHistory,
    /// History (or blame, when true) of a file of the active tab.
    FileHistory(String, bool),
    /// Interactive rebase of the commits after this one.
    InteractiveRebase(String),
    /// Open the Compare or Browse window for the active tab.
    CompareBrowse(crate::compare::Open),
    /// Submodule / LFS / sparse windows, or open a submodule as a tab (repotools.rs).
    Tool(crate::repotools::ToolAction),
    /// Stash, .gitignore, patches, custom actions (`crate::wc`, applied in app/workcopy.rs).
    Wc(crate::wc::WcAction),
    /// New pull request form for `head` into `base` (a branch dropped on a branch).
    CreatePr {
        head: String,
        base: String,
    },
    /// Open a branch workflow dialog (rename, upstream, tag details, merge options, worktrees …).
    Branch(crate::branchui::Open),
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

/// Branches FoxLayers deleted in a repository: [(name, tip)] and when (unix seconds).
type DeletedBranches = (PathBuf, Vec<(String, String)>, i64);

/// The light that runs along under the tab strip while a git job works: a soft segment
/// that eases across, then comes again.
fn job_line(painter: &egui::Painter, line: egui::Rect, color: egui::Color32, time: f64) {
    let w = line.width();
    let seg = (w * 0.28).max(80.0);
    let t = ((time * 0.7).fract()) as f32;
    // ease in and out across the strip
    let e = t * t * (3.0 - 2.0 * t);
    let x = line.left() - seg + e * (w + seg);
    let steps = 24;
    for k in 0..steps {
        let a = k as f32 / steps as f32;
        let b = (k + 1) as f32 / steps as f32;
        let x0 = (x + a * seg).clamp(line.left(), line.right());
        let x1 = (x + b * seg).clamp(line.left(), line.right());
        if x1 <= x0 {
            continue;
        }
        // brightest in the middle of the segment
        let glow = 1.0 - ((a + b) - 1.0).abs();
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, line.top()), egui::pos2(x1, line.bottom())),
            0.0,
            crate::theme::alpha(color, 0.15 + 0.85 * glow),
        );
    }
}

/// The zoom of Settings → General → Compact.
pub(super) const COMPACT_ZOOM: f32 = 0.9;

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    open_tabs: Vec<String>,
    active: usize,
    #[serde(default)]
    recent: Vec<String>,
    #[serde(default)]
    projects: Vec<Project>,
    dark: Option<bool>,
    /// The look the saved theme was picked in (1 = the FoxTrace look: light by default — older
    /// saves switch to it once; 2 = the chat-first shell: the theme follows the system — older
    /// saves switch to that once).
    #[serde(default)]
    look: u32,
    /// The theme follows the system's appearance (dark / light).
    #[serde(default)]
    theme_system: Option<bool>,
    /// Compact: everything a little smaller and denser (zoom 0.9).
    #[serde(default)]
    compact: bool,
    #[serde(default)]
    auto_fetch_min: Option<u32>,
    /// Commit / push guard (secrets, big files); on unless turned off.
    #[serde(default)]
    guard: Option<bool>,
    /// Branches the guard warns about pushing to straight (comma-separated).
    #[serde(default)]
    protected_branches: Option<String>,
    /// Active GitHub login (older versions had only this one account).
    #[serde(default)]
    github_login: Option<String>,
    /// Every connected GitHub login; their tokens live in the keychain, never in this file.
    #[serde(default)]
    github_accounts: Vec<String>,
    /// Folder the last clone went into.
    #[serde(default)]
    clone_parent: Option<String>,
    /// Unix time of the last automatic update check.
    #[serde(default)]
    last_update_check: i64,
    /// "Skip This Version" in the update window: not offered again by the daily check.
    #[serde(default)]
    skip_version: Option<String>,
    /// Closing the window leaves FoxLayers running in the menu bar (macOS; None = on).
    #[serde(default)]
    menu_bar: Option<bool>,
    #[serde(default)]
    agent_tasks: Vec<agents::SavedTask>,
    #[serde(default)]
    last_agent: Option<agents::AgentKind>,
    /// The model picked last in New chat, per agent.
    #[serde(default)]
    agent_models: Vec<(agents::AgentKind, String)>,
    /// Code editor picked in Settings (None = automatic).
    #[serde(default)]
    editor: Option<String>,
    #[serde(default)]
    terminal_font: Option<f32>,
    /// New agent chats start in Chat or Terminal mode.
    #[serde(default)]
    agent_mode: agents::StartMode,
    #[serde(default)]
    agent_profiles: Vec<crate::prompts::Profile>,
    #[serde(default)]
    snippets: Vec<crate::prompts::Snippet>,
    /// Workspace setup per repository for agent chats.
    #[serde(default)]
    agent_repos: Vec<(PathBuf, agents::workspace::RepoCfg)>,
    #[serde(default)]
    agent_drafts: Vec<agents::Draft>,
    /// Download and install updates by itself (None = on).
    #[serde(default)]
    auto_update: Option<bool>,
    /// Custom actions, commit templates, patch folder (`crate::wc`).
    #[serde(default)]
    wc: workcopy::WcSaved,
    /// Diff layout / whitespace / tab width / syntax highlighting.
    #[serde(default)]
    diff: crate::diffopts::DiffPrefs,
    /// Hidden / solo / pinned branches and graph scope, per repository.
    #[serde(default)]
    graph_prefs: Vec<(PathBuf, crate::histfilter::Prefs)>,
    /// Changes lists grouped by folder (List | Tree).
    #[serde(default)]
    changes_tree: bool,
    /// Custom agents (Settings → Custom agents).
    #[serde(default)]
    custom_agents: Vec<agents::custom::CustomAgent>,
    /// Scheduled agent runs.
    #[serde(default)]
    automations: Vec<agents::automations::Automation>,
    /// Connected Linear account (its API key lives in the keychain).
    #[serde(default)]
    linear: Option<String>,
    /// ClickUp: account, workspace, List → project mapping, write-back choices (the token
    /// lives in the keychain).
    #[serde(default)]
    clickup: crate::clickup::Config,
    /// The browser-style project tab strip above the title bar (Settings → Appearance; off by
    /// default — the project rail lists the projects).
    #[serde(default)]
    show_project_tabs: bool,
    /// Project menu: last place and open groups per project, folded to icons (`crate::nav`).
    #[serde(default)]
    nav: crate::nav::model::NavSaved,
    /// Notification sounds (Settings → Notifications).
    #[serde(default)]
    sounds: crate::sound::Prefs,
    /// System notifications (Settings → Notifications).
    #[serde(default)]
    notifications: crate::notifications::Prefs,
    /// The floating status: on / off, where it was left (`app/floating.rs`).
    #[serde(default)]
    floating: floating::FloatSaved,
}

/// Result of looking for `git` at startup.
enum GitCheck {
    Checking(Receiver<Result<String, String>>),
    Found,
    Missing(String),
}

enum FetchMsg {
    Tab { id: u64, ok: bool, text: String },
    Done,
}

// Kept from the RustTree days so saved state carries over after the rename.
/// See `Saved::look`.
const LOOK: u32 = 2;
const STORAGE_KEY: &str = "rusttree_state";

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

pub struct FoxGitApp {
    tabs: Vec<RepoTab>,
    active: usize,
    next_id: u64,
    projects: Vec<Project>,
    dark: bool,
    /// The theme follows the system (Settings → General → Theme: System).
    theme_system: bool,
    /// Settings → General → Compact (the zoom factor follows it).
    compact: bool,

    show_launcher: bool,
    launcher: LauncherState,
    scan_rx: Option<Receiver<Vec<PathBuf>>>,
    drag_tab: Option<usize>,
    scroll_to_active: bool,

    job_tx: Sender<JobDone>,
    job_rx: Receiver<JobDone>,
    queue: VecDeque<Job>,
    running: Option<String>,
    running_tab: Option<u64>,
    /// When the running job started (the status bar's clock).
    running_since: Option<Instant>,
    /// The job that just ended (title, ok, when): the status bar flashes ✓ / ✕ for a moment.
    last_job: Option<(String, bool, Instant)>,

    log: Vec<LogEntry>,
    show_log: bool,
    /// Git console: the command being typed, earlier ones, filter.
    console_input: String,
    console_history: Vec<String>,
    console_filter: String,
    toast: Option<(String, bool, Instant)>,
    dialog: Option<Dialog>,
    was_focused: bool,

    // credential prompts
    ask_rx: Option<Receiver<AskRequest>>,
    ask_queue: VecDeque<AskRequest>,
    ask_input: String,
    ask_remember: bool,
    ask_focus: bool,
    cred_cache: HashMap<String, String>,

    /// Clean up branches window.
    cleanup: Option<crate::cleanup::Cleanup>,
    /// Undo history window.
    undo_history: Option<crate::undo::History>,
    /// File history / blame windows.
    file_hist: Vec<crate::filehist::FileHistory>,
    /// Compare and Browse windows.
    cb: crate::compare::Windows,
    /// Interactive rebase window.
    rebase: Option<crate::rebase::Editor>,
    /// Branch workflow dialogs (`branchui`).
    bw: crate::branchui::BranchUi,
    /// Branches FoxLayers deleted: (repo, [(name, tip)], unix time) — Undo brings them back.
    deleted_branches: Vec<DeletedBranches>,

    // commit / push guard
    guard_on: bool,
    protected_branches: String,

    // auto-fetch
    auto_fetch_min: u32,
    last_auto_fetch: Instant,
    fetch_rx: Option<Receiver<FetchMsg>>,
    fetch_manual: bool,

    github: GitHub,
    clone_parent: String,
    /// Options of the open Clone dialog (sparse.rs).
    clone_form: Option<crate::sparse::CloneForm>,

    git_check: GitCheck,
    show_about: bool,
    logo: Option<egui::TextureHandle>,
    update: Option<Release>,
    update_rx: Option<Receiver<update::CheckResult>>,
    last_update_check: i64,
    /// Download / install state of `update`.
    updater: update::Updater,
    auto_update: bool,
    /// "Restart now?" while agents or git jobs are running.
    update_confirm: bool,
    /// The update window (the Sparkle-style "a new version is available").
    update_offer: bool,
    /// The update card's "What's new" is unfolded.
    update_notes: bool,
    skip_version: Option<String>,
    /// Notification sounds: prefs (`Saved::sounds`) + what rings this frame.
    pub(crate) sounds: crate::sound::Sounds,
    /// System notifications: on, also while in front (`Saved::notifications`).
    pub(crate) notify_prefs: crate::notifications::Prefs,
    /// The floating status on the screen while FoxLayers isn't in front (`app/floating.rs`).
    floating: floating::Floating,
    /// The menu bar wolf; closing the window keeps FoxLayers running there (`keep_running`)
    /// unless it's quitting for real (Quit in its menu, an update's restart).
    menubar: crate::menubar::MenuBar,
    keep_running: bool,
    quitting: bool,
    /// "Still running in the menu bar" was said once this session.
    told_menubar: bool,
    /// The quick panel under the menu bar wolf (`app/popover.rs`).
    popover: popover::Popover,
    publish: Option<PendingPublish>,
    /// Commit all: the commit that waits for its Stage all job (tab id, the commit).
    commit_after_stage: Option<(u64, Op)>,
    next_tag: u64,
    agents: agents::Agents,
    /// Agent usage / plan limits (toolbar chip, Usage window).
    usage: crate::usage::Usage,
    hub: hub::Hub,
    inbox: crate::inbox::Inbox,
    linear: crate::linear::Linear,
    clickup: crate::clickup::ClickUp,
    /// Home is shown (the first page; ⌂ in the rail).
    show_home: bool,
    /// The project tab strip (Settings → Appearance → Show project tabs).
    show_tabs: bool,
    /// Notification log, jump bar files (`crate::shell`).
    shell: crate::shell::ShellState,
    /// Project menu state saved per project (`crate::nav`), and the session's part.
    nav: crate::nav::model::NavSaved,
    navui: chrome::NavUi,
    /// Home's composer, tasks panel … (`crate::home`).
    home: crate::home::HomeState,
    palette: crate::palette::Palette,
    settings: settings::SettingsState,
    editor_pref: Option<String>,
    term_font: f32,
    /// Stash / .gitignore / patch / custom action windows and settings (`crate::wc`).
    wc: workcopy::WcState,
    /// Folders sent by a second `foxlayers <path>` (single instance).
    incoming: Option<Receiver<Vec<String>>>,
    #[cfg(debug_assertions)]
    demo_done: bool,
    /// Dev only: pretend a GitHub account is connected (fake PR data, no network).
    #[cfg(debug_assertions)]
    demo_token: bool,
    /// Dev only: `FOXGIT_SHOT` screenshot already requested.
    #[cfg(debug_assertions)]
    shot_asked: bool,
}

impl FoxGitApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial: Vec<String>,
        incoming: Option<Receiver<Vec<String>>>,
    ) -> Self {
        let saved: Saved = cc
            .storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default();
        let (job_tx, job_rx) = channel();
        let dark = if saved.look < 1 {
            false
        } else {
            saved.dark.unwrap_or(false)
        };
        // the chat-first shell follows the system's appearance (once for older saves)
        let theme_system = if saved.look < 2 {
            true
        } else {
            saved.theme_system.unwrap_or(true)
        };
        crate::theme::install_fonts(&cc.egui_ctx);
        if saved.compact {
            cc.egui_ctx.set_zoom_factor(COMPACT_ZOOM);
        }
        agents::custom::set(saved.custom_agents.clone());
        agents::hooks::start(&cc.egui_ctx); // before the chats get their environment
        crate::notifications::install(&cc.egui_ctx); // their clicks open chats
        std::thread::spawn(agents::attach::prune_staging);
        let mut app = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            projects: if saved.projects.is_empty() {
                // migrate the old "recent" list
                saved
                    .recent
                    .iter()
                    .enumerate()
                    .map(|(i, p)| Project {
                        path: p.clone(),
                        pinned: false,
                        last_opened: -(i as i64),
                    })
                    .collect()
            } else {
                saved.projects.clone()
            },
            dark,
            theme_system,
            compact: saved.compact,
            show_launcher: false,
            launcher: LauncherState::default(),
            scan_rx: None,
            drag_tab: None,
            scroll_to_active: true,
            job_tx,
            job_rx,
            queue: VecDeque::new(),
            running: None,
            running_tab: None,
            running_since: None,
            last_job: None,
            log: Vec::new(),
            show_log: false,
            console_input: String::new(),
            console_history: Vec::new(),
            console_filter: String::new(),
            toast: None,
            dialog: None,
            was_focused: true,
            ask_rx: {
                let ctx = cc.egui_ctx.clone();
                askpass::start(move || ctx.request_repaint())
            },
            ask_queue: VecDeque::new(),
            ask_input: String::new(),
            ask_remember: true,
            ask_focus: true,
            cred_cache: HashMap::new(),
            cleanup: None,
            undo_history: None,
            file_hist: Vec::new(),
            cb: Default::default(),
            rebase: None,
            bw: Default::default(),
            deleted_branches: Vec::new(),
            guard_on: saved.guard.unwrap_or(true),
            protected_branches: saved.protected_branches.clone().unwrap_or_default(),
            auto_fetch_min: saved.auto_fetch_min.unwrap_or(10),
            // first automatic fetch ~30 s after start
            last_auto_fetch: Instant::now()
                .checked_sub(Duration::from_secs(
                    saved.auto_fetch_min.unwrap_or(10) as u64 * 60,
                ))
                .and_then(|t| t.checked_add(Duration::from_secs(30)))
                .unwrap_or_else(Instant::now),
            fetch_rx: None,
            fetch_manual: false,
            github: GitHub::new(
                &cc.egui_ctx,
                if saved.github_accounts.is_empty() {
                    saved.github_login.iter().cloned().collect()
                } else {
                    saved.github_accounts.clone()
                },
                saved.github_login.clone(),
            ),
            clone_parent: saved.clone_parent.clone().unwrap_or_else(dirs_home),
            clone_form: None,
            git_check: GitCheck::Found,
            show_about: false,
            logo: None,
            update: None,
            update_rx: None,
            last_update_check: saved.last_update_check,
            updater: update::Updater::default(),
            auto_update: saved.auto_update.unwrap_or(true),
            update_confirm: false,
            update_offer: false,
            update_notes: false,
            skip_version: saved.skip_version.clone(),
            sounds: crate::sound::Sounds::new(saved.sounds.clone()),
            notify_prefs: saved.notifications.clone(),
            floating: floating::Floating::new(saved.floating.clone()),
            menubar: Default::default(),
            keep_running: saved.menu_bar.unwrap_or(true),
            quitting: false,
            told_menubar: false,
            popover: Default::default(),
            publish: None,
            commit_after_stage: None,
            next_tag: 1,
            agents: agents::Agents::new(
                &cc.egui_ctx,
                saved.agent_tasks.clone(),
                saved.last_agent,
                saved.agent_profiles.clone(),
                saved.snippets.clone(),
                saved.agent_repos.clone().into_iter().collect(),
                saved.agent_drafts.clone(),
            ),
            usage: crate::usage::Usage::new(&cc.egui_ctx),
            hub: hub::Hub::new(&cc.egui_ctx),
            inbox: crate::inbox::Inbox::default(),
            linear: crate::linear::Linear::new(&cc.egui_ctx, saved.linear.clone()),
            clickup: crate::clickup::ClickUp::new(&cc.egui_ctx, saved.clickup.clone()),
            show_home: false,
            show_tabs: saved.show_project_tabs,
            shell: Default::default(),
            nav: saved.nav.clone(),
            navui: Default::default(),
            home: Default::default(),
            palette: Default::default(),
            settings: Default::default(),
            editor_pref: saved.editor.clone(),
            term_font: saved.terminal_font.unwrap_or(13.0),
            wc: workcopy::WcState::new(saved.wc.clone()),
            incoming,
            #[cfg(debug_assertions)]
            demo_done: false,
            #[cfg(debug_assertions)]
            demo_token: false,
            #[cfg(debug_assertions)]
            shot_asked: false,
        };
        crate::desktop::set_preferred_editor(app.editor_pref.clone());
        crate::histfilter::set_saved(saved.graph_prefs.clone());
        app.agents.last_mode = saved.agent_mode;
        app.agents.last_models = saved.agent_models.clone();
        app.agents.auto.list = saved.automations.clone();
        crate::terminal::set_font_size(app.term_font);
        crate::diffopts::init(saved.diff);
        crate::filetree::set_tree_mode(saved.changes_tree);
        app.apply_theme(&cc.egui_ctx);
        app.start_git_check(&cc.egui_ctx);
        // a new version shows as soon as FoxLayers opens (unless it just looked)
        if chrono::Utc::now().timestamp() - app.last_update_check > UPDATE_RECHECK_ON_START {
            app.start_update_check(&cc.egui_ctx, false);
        }
        // Started by the updater after installing (update.rs): come to the front and say so.
        if std::env::var_os("FOXGIT_UPDATED").is_some() {
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            app.notify(format!("FoxLayers updated to {}", update::VERSION), true);
        }
        if let Some(log) = crate::crash_log_path().filter(|p| p.exists()) {
            let prev = log.with_file_name("crash-previous.log");
            if std::fs::rename(&log, &prev).is_ok() {
                app.notify(
                    format!(
                        "FoxLayers hit an internal error last time. Details: {} — please attach it when reporting the bug.",
                        prev.display()
                    ),
                    false,
                );
            }
        }

        for p in &saved.open_tabs {
            app.open_repo_quiet(Path::new(p));
        }
        app.active = saved.active.min(app.tabs.len().saturating_sub(1));
        for p in initial {
            app.open_repo(Path::new(&p));
        }
        // the last project, where it was; no project yet: open or clone one
        app.show_home = false;
        app.show_launcher = app.tabs.is_empty();
        app
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        theme::apply(ctx, self.dark);
    }

    fn start_git_check(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::shellenv::check_git());
            ctx.request_repaint();
        });
        self.git_check = GitCheck::Checking(rx);
    }

    /// `manual` = from the menu: always report the result.
    fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        if !update::enabled() || self.update_rx.is_some() {
            return;
        }
        self.last_update_check = chrono::Utc::now().timestamp();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((manual, update::check()));
            ctx.request_repaint();
        });
        self.update_rx = Some(rx);
    }

    fn poll_checks(&mut self, ctx: &egui::Context) {
        if let GitCheck::Checking(rx) = &self.git_check {
            if let Ok(res) = rx.try_recv() {
                self.git_check = match res {
                    Ok(_) => GitCheck::Found,
                    Err(e) => GitCheck::Missing(e),
                };
            }
        }
        if let Some(rx) = &self.update_rx {
            if let Ok((manual, res)) = rx.try_recv() {
                self.update_rx = None;
                match res {
                    // skipped in the update window: the daily check stays quiet about it
                    Ok(Some(rel))
                        if !manual && self.skip_version.as_deref() == Some(rel.version()) => {}
                    Ok(Some(rel)) => {
                        let same = self.update.as_ref().map(|r| r.version()) == Some(rel.version());
                        let busy_or_ready = matches!(
                            self.updater.stage,
                            update::Stage::Downloading { .. }
                                | update::Stage::Ready(_)
                                | update::Stage::Installing
                        );
                        if !(same && busy_or_ready) {
                            if self.auto_update && self.updater.install().automatic() && !manual {
                                // downloads in the background; the card shows it at once
                                self.updater.start(&rel, ctx);
                                self.update_offer = true;
                                os_notify(
                                    ctx,
                                    &self.notify_prefs,
                &mut self.floating,
                                    "FoxLayers update",
                                    &format!(
                                        "FoxLayers {} is downloading in the background — keep working",
                                        rel.version()
                                    ),
                                    None,
                                );
                            } else {
                                // the update window: release notes, Install / Skip / Later
                                self.update_offer = true;
                                self.notify(
                                    format!("FoxLayers {} is available", rel.version()),
                                    true,
                                );
                            }
                        } else if manual {
                            self.update_offer = true;
                            self.notify(
                                update_status_text(&self.updater.stage, rel.version()),
                                true,
                            );
                        }
                        self.update = Some(rel);
                    }
                    Ok(None) if manual => self.notify(
                        format!("You're on the latest version ({})", update::VERSION),
                        true,
                    ),
                    Err(e) if manual => self.notify(format!("Update check failed: {e}"), false),
                    _ => {}
                }
            }
        }
    }

    fn poll_updater(&mut self, ctx: &egui::Context) {
        match self.updater.poll() {
            Some(Ok(v)) => {
                let text = format!(
                    "FoxLayers {v} is ready — it installs when you quit, or click Restart to update"
                );
                os_notify(
                    ctx,
                    &self.notify_prefs,
                    &mut self.floating,
                    "FoxLayers update ready",
                    &text,
                    None,
                );
                self.notify(text, true);
                self.update_offer = true;
                // Dev only: FOXGIT_DEMO=updatenow restarts into the update right away.
                #[cfg(debug_assertions)]
                if std::env::var("FOXGIT_DEMO")
                    .is_ok_and(|d| d.split(',').any(|p| p == "updatenow"))
                {
                    self.restart_to_update(ctx);
                }
            }
            Some(Err(e)) => self.notify(
                format!("Automatic update failed: {e}. The Update button opens the download page."),
                false,
            ),
            None => {}
        }
    }

    /// Toolbar button click: download, restart into the new version, or open the page.
    fn update_clicked(&mut self, ctx: &egui::Context) {
        let Some(rel) = self.update.clone() else {
            return;
        };
        let automatic = self.updater.install().automatic();
        match &self.updater.stage {
            update::Stage::Ready(_) => {
                if self.running.is_some() || !self.queue.is_empty() || self.agents.any_running() {
                    self.update_confirm = true;
                } else {
                    self.restart_to_update(ctx);
                }
            }
            update::Stage::Downloading { .. } | update::Stage::Installing => {
                self.update_offer = true;
            }
            update::Stage::Idle if automatic => {
                self.update_offer = true;
            }
            _ => ctx.open_url(egui::OpenUrl::new_tab(rel.page())),
        }
    }

    /// The update card, top right over the window — never in the way: FoxLayers keeps working
    /// while it's up and while the update downloads (on a thread). What's new folds open; then
    /// Install Update / Skip This Version / Later, a progress bar while it downloads, Restart now
    /// or Later (installs when you quit) once it's checked and ready. × hides it (the title bar's
    /// pill brings it back).
    fn update_offer_ui(&mut self, ctx: &egui::Context) {
        if !self.update_offer {
            return;
        }
        let Some(rel) = self.update.clone() else {
            self.update_offer = false;
            return;
        };
        let p = theme::palette(self.dark);
        let logo = self.shell.logo(ctx);
        let automatic = self.updater.install().automatic();
        let (mut install, mut skip, mut later, mut relaunch, mut page) =
            (false, false, false, false, false);
        egui::Window::new("FoxLayers update")
            .id(egui::Id::unique("update_card"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 64.0))
            .fixed_size(egui::vec2(380.0, 0.0))
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(p.base)
                    .stroke(egui::Stroke::new(1.0, p.border_strong))
                    .corner_radius(12.0)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                let ready = matches!(self.updater.stage, update::Stage::Ready(_));
                ui.horizontal_top(|ui| {
                    if let Some(id) = logo {
                        ui.add(egui::Image::new((id, egui::vec2(40.0, 40.0))).corner_radius(9.0));
                        ui.add_space(4.0);
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(theme::weighted_job(
                                &format!(
                                    "FoxLayers {} {}",
                                    rel.version(),
                                    if ready { "is ready" } else { "is out" }
                                ),
                                14.5,
                                theme::BOLD,
                                p.text_strong,
                            ));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(egui::Button::new("×").frame(false))
                                    .on_hover_text("Hide — the update button in the title bar brings it back")
                                    .clicked()
                                {
                                    later = true;
                                }
                            });
                        });
                        ui.label(
                            RichText::new(match &self.updater.stage {
                                update::Stage::Ready(_) => format!(
                                    "You have {}. It's downloaded and checked — restart when it suits you, or it installs when you quit.",
                                    update::VERSION
                                ),
                                update::Stage::Downloading { .. } => format!(
                                    "You have {}. It downloads in the background — keep working.",
                                    update::VERSION
                                ),
                                _ => format!("You have {}.", update::VERSION),
                            })
                            .small()
                            .color(p.subtext),
                        );
                    });
                });
                ui.add_space(6.0);
                // what's new, folded
                let caret = if self.update_notes { "▾" } else { "▸" };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!("{caret} What's new")).color(p.text),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    self.update_notes = !self.update_notes;
                }
                if self.update_notes {
                    egui::Frame::new()
                        .fill(p.stripe)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    if rel.notes.trim().is_empty() {
                                        ui.label(
                                            RichText::new("No notes for this version.")
                                                .color(p.faint),
                                        );
                                        if !rel.page().is_empty()
                                            && ui.link("Open the release page").clicked()
                                        {
                                            page = true;
                                        }
                                    } else {
                                        crate::markdown::show(ui, &rel.notes);
                                    }
                                });
                        });
                }
                ui.add_space(8.0);
                match &self.updater.stage {
                    update::Stage::Downloading { done, total } => {
                        let f = if *total > 0 {
                            *done as f32 / *total as f32
                        } else {
                            0.0
                        };
                        ui.add(egui::ProgressBar::new(f).desired_width(ui.available_width()).text(
                            format!(
                                "Downloading… {:.1} / {:.1} MB",
                                *done as f64 / 1e6,
                                *total as f64 / 1e6
                            ),
                        ));
                    }
                    update::Stage::Ready(_) => {
                        ui.horizontal(|ui| {
                            if theme::primary_button(ui, "Restart now", true)
                                .on_hover_text("Quit, install and open the new version (asks first while agents work)")
                                .clicked()
                            {
                                relaunch = true;
                            }
                            if ui
                                .button("Later")
                                .on_hover_text("It installs by itself when you quit FoxLayers")
                                .clicked()
                            {
                                later = true;
                            }
                        });
                    }
                    update::Stage::Failed(e) => {
                        ui.label(RichText::new(format!("The update failed: {e}")).color(p.red));
                        ui.horizontal(|ui| {
                            if ui.button("Open the download page").clicked() {
                                page = true;
                            }
                            if ui.button("Close").clicked() {
                                later = true;
                            }
                        });
                    }
                    update::Stage::Idle | update::Stage::Installing => {
                        ui.horizontal(|ui| {
                            let label = if automatic { "Install Update" } else { "Download" };
                            if theme::primary_button(ui, label, true)
                                .on_hover_text(if automatic {
                                    "Downloads in the background — keep working; you choose when to restart"
                                } else {
                                    "Open the download page"
                                })
                                .clicked()
                            {
                                install = true;
                            }
                            if ui.button("Later").clicked() {
                                later = true;
                            }
                            if ui.button("Skip This Version").clicked() {
                                skip = true;
                            }
                        });
                    }
                }
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.auto_update,
                    RichText::new("Download updates by myself (you choose when to restart)")
                        .small(),
                );
            });
        if install {
            if automatic {
                self.updater.start(&rel, ctx);
            } else {
                page = true;
            }
        }
        if relaunch {
            self.update_offer = false;
            self.update_clicked(ctx);
        }
        if skip {
            self.skip_version = Some(rel.version().to_string());
            self.update = None;
            self.update_offer = false;
        }
        if page {
            ctx.open_url(egui::OpenUrl::new_tab(rel.page()));
        }
        if later {
            self.update_offer = false;
        }
    }

    /// The menu bar wolf (macOS): its frame and menu, what was picked there, and the window's ✕
    /// hiding FoxLayers into the menu bar instead of quitting (agents keep working).
    fn menubar_logic(&mut self, ctx: &egui::Context) {
        // screenshots (dev) never touch the menu bar or the close button
        #[cfg(debug_assertions)]
        if std::env::var_os("FOXGIT_SHOT").is_some() {
            return;
        }
        let ws = self.agents.workspaces();
        let scale = ctx
            .input(|i| i.viewport().native_pixels_per_point)
            .unwrap_or(2.0);
        let events = self.menubar.tick(ctx, &ws, self.keep_running, scale);
        for e in events {
            match e {
                crate::menubar::Event::Popover(anchor) => {
                    self.popover.toggle(anchor, ctx.input(|i| i.time));
                    if self.popover.open {
                        self.menubar.activate();
                    }
                }
                crate::menubar::Event::Open => self.menubar.show_window(ctx),
                crate::menubar::Event::OpenChat(repo, id) => {
                    self.menubar.show_window(ctx);
                    self.go_chat(&repo, id, ctx);
                }
                crate::menubar::Event::KeepRunning(on) => self.keep_running = on,
                crate::menubar::Event::Quit => {
                    self.quitting = true;
                    self.menubar.show_window(ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        // the quick panel is drawn by `ui`, which doesn't run for a hidden window unless asked
        if self.popover.open && self.menubar.hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
        // ⌘Q: like closing the window while FoxLayers keeps running in the menu bar (agents
        // keep working); it quits from the wolf's menu (or when that's off)
        let quit_key = self.menubar.take_quit(ctx);
        if quit_key && !(self.keep_running && self.menubar.available()) {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let close = ctx.input(|i| i.viewport().close_requested());
        if (close || quit_key) && self.keep_running && !self.quitting && self.menubar.available() {
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            self.menubar.hide_window(ctx);
            if !self.told_menubar && self.notify_prefs.on {
                self.told_menubar = true;
                let working = ws
                    .iter()
                    .filter(|w| w.group == crate::agents::overview::Group::Working)
                    .count();
                crate::notifications::send(
                    "FoxLayers is still running",
                    &if working > 0 {
                        format!("{working} agent(s) keep working — the wolf in the menu bar brings the window back or quits")
                    } else {
                        "In the menu bar — the wolf there brings the window back or quits"
                            .to_string()
                    },
                    None,
                );
            }
        }
    }

    fn restart_to_update(&mut self, ctx: &egui::Context) {
        self.update_confirm = false;
        match self.updater.install_now(true) {
            Ok(()) => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.notify(format!("Couldn't start the update: {e}"), false),
        }
    }

    fn update_confirm_ui(&mut self, ctx: &egui::Context) {
        if !self.update_confirm {
            return;
        }
        let mut restart = false;
        let mut later = false;
        let agents = self.agents.any_running();
        egui::Modal::new(egui::Id::unique("update_confirm")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Restart to update?");
            ui.add_space(6.0);
            ui.label(if agents {
                "Agents are still working. Restarting stops them; their chats and worktrees stay, \
                 and you can continue them after the restart."
            } else {
                "A git job is still running. Restarting now stops it."
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Restart now").clicked() {
                    restart = true;
                }
                if ui.button("Later (installs when you quit)").clicked() {
                    later = true;
                }
            });
        });
        if restart {
            self.restart_to_update(ctx);
        } else if later || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.update_confirm = false;
        }
    }

    fn git_missing_banner(&mut self, ui: &mut egui::Ui) {
        let GitCheck::Missing(err) = &self.git_check else {
            return;
        };
        let err = err.clone();
        let p = theme::palette(self.dark);
        let mut retry = false;
        egui::Panel::top("git_missing")
            .frame(
                egui::Frame::new()
                    .fill(theme::alpha(p.red, 0.14))
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⚠").size(16.0).color(p.red));
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Git was not found on this computer")
                                .strong()
                                .color(p.text_strong),
                        );
                        let hint = if cfg!(target_os = "macos") {
                            "FoxLayers needs Git to commit, pull and push. Install it with  xcode-select --install  (or from git-scm.com), then click Retry."
                        } else {
                            "FoxLayers needs Git to commit, pull and push. Install it from git-scm.com, then click Retry."
                        };
                        ui.label(RichText::new(hint).color(p.subtext));
                        if !err.is_empty() {
                            ui.label(RichText::new(err.as_str()).small().color(p.faint));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Retry").clicked() {
                            retry = true;
                        }
                        if theme::primary_button(ui, "Download Git", true).clicked() {
                            ui.ctx()
                                .open_url(egui::OpenUrl::new_tab("https://git-scm.com/downloads"));
                        }
                    });
                });
            });
        if retry {
            let ctx = ui.ctx().clone();
            self.start_git_check(&ctx);
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        if self.logo.is_none() {
            if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
                "../assets/icon/foxlayers-512.png"
            )) {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                self.logo = Some(ctx.load_texture("foxgit_logo", img, Default::default()));
            }
        }
        let mut open = true;
        let mut check = false;
        egui::Window::new("About FoxLayers")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -30.0])
            .show(ctx, |ui| {
                let p = theme::pal(ui);
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.add(egui::Image::new((logo.id(), egui::vec2(112.0, 112.0))));
                    }
                    ui.label(
                        RichText::new("FoxLayers")
                            .size(24.0)
                            .strong()
                            .color(p.text_strong),
                    );
                    ui.label(
                        RichText::new(format!("Version {}", update::VERSION)).color(p.subtext),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("A fast, friendly Git client.").color(p.text));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if let Some(url) = update::repo_url() {
                            if ui.link("Website").clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
                            }
                            if ui.link("Report a problem").clicked() {
                                ui.ctx()
                                    .open_url(egui::OpenUrl::new_tab(format!("{url}/issues")));
                            }
                        }
                        if ui.link("Open-source licenses").clicked() {
                            open_licenses(ui.ctx());
                        }
                    });
                    ui.add_space(6.0);
                    if update::enabled() && ui.button("Check for updates").clicked() {
                        check = true;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("© 2026 FoxLayers contributors · MIT License")
                            .small()
                            .color(p.faint),
                    );
                });
            });
        if check {
            self.start_update_check(ctx, true);
        }
        self.show_about = open;
    }

    fn open_repo_quiet(&mut self, path: &Path) -> bool {
        let id = self.next_id;
        self.next_id += 1;
        match RepoTab::open(id, path, DEFAULT_COMMIT_LIMIT) {
            Ok(tab) => {
                let p = tab.path.display().to_string();
                if let Some(i) = self.tabs.iter().position(|t| t.path == tab.path) {
                    self.active = i;
                } else {
                    self.tabs.push(tab);
                    self.active = self.tabs.len() - 1;
                    self.restore_place(self.active);
                }
                let now = chrono::Utc::now().timestamp();
                match self.projects.iter_mut().find(|x| x.path == p) {
                    Some(x) => x.last_opened = now,
                    None => self.projects.push(Project {
                        path: p,
                        pinned: false,
                        last_opened: now,
                    }),
                }
                self.show_launcher = false;
                self.show_home = false;
                self.scroll_to_active = true;
                true
            }
            Err(_) => false,
        }
    }

    pub fn open_repo(&mut self, path: &Path) {
        if !self.open_repo_quiet(path) {
            let msg = match Repo::open(path) {
                Err(e) => e,
                Ok(_) => "Unknown error".into(),
            };
            self.notify(format!("Cannot open {}: {msg}", path.display()), false);
        }
    }

    fn notify(&mut self, text: String, ok: bool) {
        self.shell.log(&text, ok);
        self.toast = Some((text, ok, Instant::now()));
    }

    /// Each project's running / waiting git jobs (`RepoTab::jobs`), once a frame.
    fn refresh_tab_jobs(&mut self) {
        for t in &mut self.tabs {
            t.jobs.clear();
            if self.running_tab == Some(t.id) {
                if let Some(r) = &self.running {
                    t.jobs.push(r.clone());
                }
            }
            for j in &self.queue {
                if j.tab_id == Some(t.id) {
                    t.jobs.push(j.kind.title());
                }
            }
        }
    }

    fn enqueue(&mut self, tab_id: Option<u64>, dir: PathBuf, kind: JobKind) {
        self.queue.push_back(Job {
            tab_id,
            dir,
            kind,
            after: None,
        });
    }

    fn enqueue_then(&mut self, tab_id: Option<u64>, dir: PathBuf, op: Op, after: AfterJob) {
        self.queue.push_back(Job {
            tab_id,
            dir,
            kind: JobKind::Op(op),
            after: Some(after),
        });
    }

    fn pump_jobs(&mut self, ctx: &egui::Context) {
        // Finished jobs
        while let Ok(done) = self.job_rx.try_recv() {
            self.running = None;
            self.running_tab = None;
            self.running_since = None;
            self.last_job = Some((done.title.clone(), done.ok, Instant::now()));
            let repo = done
                .tab_id
                .and_then(|id| self.tabs.iter().find(|t| t.id == id))
                .map(|t| t.name.clone())
                .unwrap_or_default();
            self.log.push(LogEntry {
                when: chrono::Local::now().format("%H:%M:%S").to_string(),
                title: done.title.clone(),
                ok: done.ok,
                text: done.text.clone(),
                repo,
            });
            if self.log.len() > 500 {
                self.log.remove(0);
            }
            if !done.ok && looks_like_auth_failure(&done.text) {
                self.cred_cache.clear();
            }
            if let Some(url) = &done.clone_url {
                self.github.clone_done(url, done.ok, &done.text);
            }
            if done.clone_url.is_some()
                || done.title.starts_with("Push")
                || done.title == "Pull"
                || done.title == "Sync"
            {
                let first = crate::git::failure_line(&done.text);
                os_notify(
                    ctx,
                    &self.notify_prefs,
                    &mut self.floating,
                    &format!("{} {}", done.title, if done.ok { "done" } else { "failed" }),
                    if done.ok { "" } else { first },
                    None,
                );
            }
            if done.ok {
                self.notify(format!("{} ✔", done.title), true);
            } else {
                let first = crate::git::failure_line(&done.text);
                self.notify(format!("{} failed: {first}", done.title), false);
            }
            // Commit all: everything is staged now — commit it (the guard looks at it first)
            if done.title == Op::StageAll.title() {
                if let Some((id, op)) = self.commit_after_stage.take() {
                    if done.ok && done.tab_id == Some(id) && self.active_id() == Some(id) {
                        match self.guard_check(&op) {
                            Some(d) => self.dialog = Some(d),
                            None => {
                                let dir = self.tabs[self.active].path.clone();
                                self.enqueue(Some(id), dir, JobKind::Op(op));
                            }
                        }
                    } else if done.ok {
                        self.notify(
                            "Everything is staged — commit it from Git → Changes".into(),
                            true,
                        );
                    }
                }
            }
            if let Some(path) = done.open_after {
                if done.ok {
                    self.open_repo(&path);
                    self.github.invalidate_local();
                }
            }
            if done.ok && (done.title.starts_with("Push") || done.title == "Sync") {
                self.watch_pushed_ci(done.tab_id, &done.title);
            }
            match done.after {
                Some(AfterJob::AgentMerged(id)) if done.ok => self.agents.mark_merged(id),
                Some(AfterJob::AgentFinished {
                    task,
                    repo,
                    branch,
                    target,
                }) => {
                    let on = target
                        .as_deref()
                        .filter(|t| crate::git::branch_contains(&repo, t, &branch));
                    self.agents.mark_finished(task, on, done.ok, &done.text);
                }
                Some(AfterJob::OpenUrl(url)) if done.ok => {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
                Some(AfterJob::CreatePr(pr)) if done.ok => self.hub.create_now(*pr),
                // even when the fetch failed (offline): start from what we have
                Some(AfterJob::AgentOn(repo, prompt, target)) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.path == repo) {
                        let name = self.tabs[i].name.clone();
                        self.agents.open_new_on(&repo, &name, &prompt, target);
                    }
                }
                Some(AfterJob::Branch(a)) => self.bw_after(a, done.ok),
                Some(AfterJob::AgentRestored(id, note)) if done.ok => {
                    self.agents.restored(id, note)
                }
                Some(AfterJob::AgentDiscarded(id)) if done.ok => {
                    self.agents.remove(id);
                    for t in &mut self.tabs {
                        if t.agent_chat == Some(id) {
                            t.agent_chat = None;
                        }
                    }
                }
                _ => {}
            }
            if let Some(id) = done.tab_id {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.reload_fast();
                    tab.start_history_load(Some(ctx));
                    if done.ok && (done.title == "Commit" || done.title == "Amend commit") {
                        tab.commit_msg.clear();
                        tab.amend = false;
                    }
                }
            }
        }

        // Start next job
        if self.running.is_none() {
            if let Some(job) = self.queue.pop_front() {
                let (title, open_after, clone_url) = match &job.kind {
                    JobKind::Op(op) => (op.title(), None, None),
                    JobKind::Clone {
                        url, parent, name, ..
                    } => (
                        format!("Clone {name}"),
                        Some(parent.join(name)),
                        Some(url.clone()),
                    ),
                };
                if let Some(url) = &clone_url {
                    self.github.clone_running(url);
                }
                self.running = Some(title.clone());
                self.running_tab = job.tab_id;
                self.running_since = Some(Instant::now());
                let tx = self.job_tx.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let out = match &job.kind {
                        JobKind::Op(op) => op.run(&job.dir),
                        JobKind::Clone {
                            url,
                            parent,
                            name,
                            opts,
                        } => crate::sparse::clone(url, parent, name, opts),
                    };
                    let _ = tx.send(JobDone {
                        tab_id: job.tab_id,
                        title,
                        ok: out.ok,
                        text: out.text,
                        open_after,
                        clone_url,
                        after: job.after,
                    });
                    ctx.request_repaint();
                });
            }
        }
    }

    fn apply_actions(&mut self, actions: Vec<Action>, ctx: &egui::Context) {
        for a in actions {
            let Some(a) = self.bw_intercept(a, ctx) else {
                continue;
            };
            match a {
                Action::Run(op) => {
                    self.remember_deleted(&op);
                    if let Some(d) = self.guard_check(&op) {
                        self.dialog = Some(d);
                    } else if let Some(tab) = self.tabs.get(self.active) {
                        let (id, dir) = (tab.id, tab.path.clone());
                        self.enqueue(Some(id), dir, JobKind::Op(op));
                    }
                }
                Action::Dialog(d) => self.dialog = Some(d),
                Action::CommitAll(op) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let (id, dir) = (tab.id, tab.path.clone());
                        self.enqueue(Some(id), dir, JobKind::Op(Op::StageAll));
                        self.commit_after_stage = Some((id, op));
                    }
                }
                Action::Wc(a) => self.wc_action(a, ctx),
                Action::Notify(text, ok) => self.notify(text, ok),
                Action::AiCommitMessage => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        match agents::AgentKind::Claude.find() {
                            Some(exe) => {
                                let (tx, rx) = channel();
                                let (dir, ctx) = (tab.path.clone(), ctx.clone());
                                std::thread::spawn(move || {
                                    let _ = tx.send(crate::aicommit::write_message(&exe, &dir));
                                    ctx.request_repaint();
                                });
                                tab.ai_msg = Some(rx);
                            }
                            None => self.notify(
                                "Install Claude Code (the `claude` command) to write commit messages with AI".into(),
                                false,
                            ),
                        }
                    }
                }
                Action::Refresh => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        tab.reload_fast();
                        tab.start_history_load(Some(ctx));
                    }
                }
                Action::AddRemote => self.open_add_remote(),
                Action::Undo => match self.undo_plan() {
                    Some(plan) => {
                        let mut text = match &plan.op {
                            Op::ResetTo { commit, mode } if mode == "soft" => format!(
                                "git reset --soft {} — the commit's changes stay staged.",
                                &commit[..7.min(commit.len())]
                            ),
                            Op::ResetTo { commit, mode } => format!(
                                "git reset --{mode} {} — uncommitted changes are kept (or it stops).",
                                &commit[..7.min(commit.len())]
                            ),
                            Op::Checkout(b) => format!("git checkout {b}"),
                            Op::RestoreBranches(list) => list
                                .iter()
                                .map(|(n, sha)| format!("git branch {n} {}", &sha[..7.min(sha.len())]))
                                .collect::<Vec<_>>()
                                .join("\n"),
                            _ => String::new(),
                        };
                        if let Some(w) = &plan.warn {
                            text.push_str("\n\n⚠ ");
                            text.push_str(w);
                        }
                        text.push_str("\n\nRepository → Undo history… goes further back.");
                        if matches!(plan.op, Op::RestoreBranches(_)) {
                            if let Some(tab) = self.tabs.get(self.active) {
                                let path = tab.path.clone();
                                if let Some(i) =
                                    self.deleted_branches.iter().rposition(|d| d.0 == path)
                                {
                                    self.deleted_branches.remove(i);
                                }
                            }
                        }
                        self.dialog = Some(Dialog::Confirm {
                            title: format!("{}?", plan.label),
                            text,
                            op: plan.op,
                            danger: plan.warn.is_some(),
                        });
                    }
                    None => self.notify("Nothing to undo".into(), false),
                },
                Action::FileHistory(path, blame) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        self.file_hist
                            .retain(|f| !(f.repo == tab.path && f.is_for(&path)));
                        self.file_hist.push(crate::filehist::FileHistory::open(
                            &tab.path, &path, blame, ctx,
                        ));
                    }
                }
                Action::CompareBrowse(req) => self.open_browse_compare(req),
                Action::CreatePr { head, base } => {
                    if !self.tabs.is_empty() {
                        let info = self.hub_info(self.active);
                        // a local branch the GitHub remote doesn't have (at this commit) is pushed first
                        let needs_push = info.locals.iter().any(|l| l.name == head && !l.pushed);
                        let title = hub::title_from_branch(&head);
                        let res = self.hub.open_create(
                            &info,
                            &head,
                            needs_push,
                            None,
                            &title,
                            "",
                            Some(&base),
                        );
                        if let Err(e) = res {
                            self.notify(e, false);
                        }
                    }
                }
                Action::InteractiveRebase(base) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        match crate::rebase::Editor::open(&tab.path, &base) {
                            Ok(e) => self.rebase = Some(e),
                            Err(e) => self.notify(e, false),
                        }
                    }
                }
                Action::UndoHistory => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        match crate::undo::History::open(&tab.path) {
                            Ok(h) => self.undo_history = Some(h),
                            Err(e) => self.notify(e, false),
                        }
                    }
                }
                Action::CleanupBranches => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let remote = tab.refs.remote_names.first().cloned();
                        let remote = tab
                            .refs
                            .remote_names
                            .iter()
                            .find(|r| *r == "origin")
                            .cloned()
                            .or(remote);
                        let mut keep: Vec<String> = self
                            .protected_branches
                            .split(',')
                            .map(|b| b.trim().to_string())
                            .filter(|b| !b.is_empty())
                            .collect();
                        if let Some(t) = tab.team() {
                            keep.extend(t.protected.iter().cloned());
                        }
                        match crate::cleanup::Cleanup::open(&tab.path, remote, &keep) {
                            Ok(c) => self.cleanup = Some(c),
                            Err(e) => self.notify(e, false),
                        }
                    }
                }
                Action::OpenPr(n) => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        tab.view = View::GitHub;
                        let path = tab.path.clone();
                        self.hub.open_item(&path, n, true);
                    }
                }
                Action::OpenRun(run, job) => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        tab.view = View::GitHub;
                        let path = tab.path.clone();
                        self.hub.open_run(&path, run, job);
                    }
                }
                Action::AskInNewChat(text) => {
                    self.new_workspace(None);
                    self.navui.new_chat.fill(&text);
                }
                Action::AskHere(text) => {
                    self.new_workspace(None);
                    self.navui.new_chat.fill(&text);
                    self.navui.new_chat.copy = None;
                }
                Action::NewAgentTask(prompt) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        if tab.repo.is_head_unborn() {
                            self.notify(
                                "Make a first commit before starting an agent — it works on a copy of your branch".into(),
                                false,
                            );
                        } else {
                            let base = if tab.refs.head_detached {
                                tab.refs
                                    .head_oid
                                    .map(|o| o.to_string())
                                    .unwrap_or_else(|| "HEAD".into())
                            } else {
                                tab.refs.head_name.clone().unwrap_or_else(|| "HEAD".into())
                            };
                            self.agents.open_new(&tab.path, &tab.name, &base, &prompt);
                        }
                    }
                }
                Action::EditRemote(name) => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let url = tab.refs.remote_urls.get(&name).cloned().unwrap_or_default();
                        self.dialog = Some(Dialog::EditRemote {
                            original: name.clone(),
                            name,
                            url,
                        });
                    }
                }
                Action::Branch(o) => self.bw_open(o, ctx),
                Action::LoadMore => {
                    if let Some(tab) = self.tabs.get_mut(self.active) {
                        tab.commit_limit *= 2;
                        tab.start_history_load(Some(ctx));
                    }
                }
                Action::Tool(a) => {
                    if let Some(path) = self
                        .tabs
                        .get_mut(self.active)
                        .and_then(|t| t.tools.apply(a))
                    {
                        self.open_repo(&path);
                    }
                }
            }
        }
    }

    fn apply_agent_actions(&mut self, acts: Vec<agents::TaskAction>) {
        for a in acts {
            match a {
                // a chat working right in the project's folder: nothing to merge, sync or reset
                // there, and discarding it only forgets the chat
                agents::TaskAction::Merge { repo, worktree, .. }
                | agents::TaskAction::Sync { repo, worktree, .. }
                | agents::TaskAction::Restore { repo, worktree, .. }
                    if worktree == repo =>
                {
                    self.notify(
                        "This chat works right in your folder — its changes are already there; commit them from Git → Changes".into(),
                        false,
                    );
                }
                agents::TaskAction::Discard {
                    task,
                    repo,
                    worktree,
                    ..
                } if worktree == repo => {
                    self.agents.remove(task);
                    self.notify(
                        "Chat removed — your folder and its branch are as they were".into(),
                        true,
                    );
                }
                agents::TaskAction::RemoveDone(list) => {
                    let n = list.len();
                    for (task, repo, worktree, branch) in list {
                        // a tab showing the copy would point at a deleted folder
                        if let Some(i) = self.tabs.iter().position(|t| t.path == worktree) {
                            self.close_tab(i);
                        }
                        if worktree != repo && worktree.exists() {
                            let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                            self.enqueue_then(
                                tab_id,
                                repo,
                                Op::AgentCleanup {
                                    worktree: worktree.display().to_string(),
                                    branch,
                                    delete_branch: true,
                                },
                                AfterJob::AgentDiscarded(task),
                            );
                        } else {
                            self.agents.remove(task);
                        }
                    }
                    self.notify(
                        if n == 1 {
                            "Chat deleted — ⌘K still finds it".to_string()
                        } else {
                            format!("{n} merged chats removed — ⌘K still finds them")
                        },
                        true,
                    );
                }
                agents::TaskAction::AddClickUpTask {
                    task,
                    repo,
                    clickup,
                } => {
                    if self.clickup.add_to_chat(task, &repo, &[clickup]) {
                        self.notify("Reading the task from ClickUp…".into(), true);
                    } else {
                        self.notify(
                            "Couldn't add it — wait for the task being read, or open Tasks".into(),
                            false,
                        );
                    }
                }
                agents::TaskAction::Review(path) => self.open_repo(&path),
                agents::TaskAction::Merge {
                    task,
                    repo,
                    worktree,
                    branch,
                    message,
                    commit_first,
                    squash,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    self.enqueue_then(
                        tab_id,
                        repo,
                        Op::AgentMerge {
                            worktree: worktree.display().to_string(),
                            branch,
                            message,
                            commit_first,
                            squash,
                        },
                        AfterJob::AgentMerged(task),
                    );
                    if squash {
                        self.notify(
                            "The agent's changes will be staged in your repository — review them in File Status and commit".into(),
                            true,
                        );
                    }
                }
                agents::TaskAction::Notify(text, ok) => self.notify(text, ok),
                agents::TaskAction::PushTo {
                    repo,
                    worktree,
                    branch,
                    target,
                    message,
                    commit_first,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    self.enqueue(
                        tab_id,
                        repo,
                        JobKind::Op(Op::AgentPush {
                            worktree: worktree.display().to_string(),
                            branch,
                            remote: target.remote,
                            message,
                            commit_first,
                            dest: Some(target.branch),
                        }),
                    );
                }
                agents::TaskAction::Sync {
                    repo,
                    worktree,
                    base,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    self.enqueue(
                        tab_id,
                        repo,
                        JobKind::Op(Op::AgentSync {
                            worktree: worktree.display().to_string(),
                            base,
                        }),
                    );
                }
                agents::TaskAction::AutoPr {
                    repo,
                    worktree,
                    branch,
                    base,
                    title,
                    body,
                    message,
                    commit_first,
                    draft,
                    land,
                } => {
                    let Some(i) = self.tabs.iter().position(|t| t.path == repo) else {
                        self.notify(
                            "Open the repository as a tab to open its pull request".into(),
                            false,
                        );
                        continue;
                    };
                    let info = self.hub_info(i);
                    let (Some(slug), Some(token), Some(remote)) =
                        (info.slug, info.token, info.remote)
                    else {
                        self.notify(
                            "Auto PR needs a GitHub remote and a connected account".into(),
                            false,
                        );
                        continue;
                    };
                    let mut pr = hub::NewPr {
                        repo: repo.clone(),
                        slug,
                        token,
                        title,
                        body,
                        head: branch.clone(),
                        base,
                        draft,
                        reviewers: Vec::new(),
                        assignees: info.login.into_iter().collect(),
                        labels: Vec::new(),
                        milestone: None,
                    };
                    let tab_id = Some(self.tabs[i].id);
                    let op = match land {
                        // "work right on [branch]": onto it, pushed, the PR from it
                        Some(l) => {
                            pr.head = l.clone();
                            Op::AgentFinish {
                                worktree: worktree.display().to_string(),
                                branch,
                                message,
                                land: Some(l),
                                merge: None,
                                push: true,
                            }
                        }
                        None => Op::AgentPush {
                            worktree: worktree.display().to_string(),
                            branch,
                            remote,
                            message,
                            commit_first,
                            dest: None,
                        },
                    };
                    self.enqueue_then(tab_id, repo, op, AfterJob::CreatePr(Box::new(pr)));
                }
                agents::TaskAction::Finish {
                    task,
                    repo,
                    worktree,
                    branch,
                    message,
                    land,
                    merge,
                    push,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    let target = merge.clone().or_else(|| land.clone());
                    self.enqueue_then(
                        tab_id,
                        repo.clone(),
                        Op::AgentFinish {
                            worktree: worktree.display().to_string(),
                            branch: branch.clone(),
                            message,
                            land,
                            merge,
                            push,
                        },
                        AfterJob::AgentFinished {
                            task,
                            repo,
                            branch,
                            target,
                        },
                    );
                }
                agents::TaskAction::Restore {
                    task,
                    repo,
                    worktree,
                    head,
                    snapshot,
                    note,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    self.enqueue_then(
                        tab_id,
                        repo,
                        Op::AgentRestore {
                            worktree: worktree.display().to_string(),
                            head,
                            snapshot,
                        },
                        AfterJob::AgentRestored(task, note),
                    );
                }
                agents::TaskAction::EditFile(path, starter) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| path.starts_with(&t.path)) {
                        if !path.exists() {
                            let _ = std::fs::write(&path, starter);
                        }
                        let rel = path
                            .strip_prefix(&tab.path)
                            .map(|r| r.display().to_string())
                            .unwrap_or_default();
                        match crate::editor::EditState::open(&tab.path, &rel) {
                            Ok(st) => tab.edit = Some(st),
                            Err(e) => self.notify(e, false),
                        }
                    }
                }
                agents::TaskAction::Board => {
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        t.agent_chat = None;
                    }
                }
                agents::TaskAction::PushPr {
                    repo,
                    worktree,
                    branch,
                    remote,
                    message,
                    commit_first,
                    compare_url,
                    base,
                    title,
                } => {
                    // GitHub remote + account: fill in the pull request here instead of the browser
                    if let Some(i) = self.tabs.iter().position(|t| t.path == repo) {
                        let info = self.hub_info(i);
                        if info.slug.is_some() && info.token.is_some() {
                            let body = message.lines().skip(2).collect::<Vec<_>>().join("\n");
                            let base = (!base.is_empty() && git2::Oid::from_str(&base).is_err())
                                .then_some(base.as_str());
                            let commit = commit_first.then(|| (worktree.clone(), message.clone()));
                            match self.hub.open_create(
                                &info,
                                &branch,
                                true,
                                commit,
                                &title,
                                body.trim(),
                                base,
                            ) {
                                Ok(()) => continue,
                                Err(e) => self.notify(e, false),
                            }
                        }
                    }
                    let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                    let op = Op::AgentPush {
                        worktree: worktree.display().to_string(),
                        branch: branch.clone(),
                        remote,
                        message,
                        commit_first,
                        dest: None,
                    };
                    match compare_url {
                        Some(url) => self.enqueue_then(tab_id, repo, op, AfterJob::OpenUrl(url)),
                        None => self.enqueue(tab_id, repo, JobKind::Op(op)),
                    }
                }
                agents::TaskAction::Discard {
                    task,
                    repo,
                    worktree,
                    branch,
                } => {
                    self.dialog = Some(Dialog::DiscardAgent {
                        task,
                        repo,
                        worktree,
                        branch,
                    })
                }
            }
        }
    }

    /// What the GitHub view needs about tab `i`: its GitHub remote (the current branch's
    /// upstream remote, else `origin`, else any GitHub remote), the token for it and the branch.
    /// After a push: watch the GitHub Actions runs of the pushed commit, so FoxLayers can say when
    /// CI passes or fails. Job titles: "Push" (current branch), "Push <local> to <remote>…",
    /// "Push <agent branch>".
    fn watch_pushed_ci(&mut self, tab_id: Option<u64>, title: &str) {
        let Some(i) = self.tabs.iter().position(|t| Some(t.id) == tab_id) else {
            return;
        };
        let info = self.hub_info(i);
        let (Some(slug), Some(token)) = (info.slug, info.token) else {
            return;
        };
        let rest = title.strip_prefix("Push").unwrap_or("").trim();
        let named = rest.split(" to ").next().filter(|b| !b.is_empty());
        let Ok(repo) = git2::Repository::open(&self.tabs[i].path) else {
            return;
        };
        let (branch, oid) = match named {
            Some(b) => match repo.find_branch(b, git2::BranchType::Local) {
                Ok(br) => (b.to_string(), br.get().target()),
                Err(_) => return,
            },
            None => match repo.head() {
                Ok(h) if h.is_branch() => (h.shorthand().unwrap_or("HEAD").to_string(), h.target()),
                _ => return,
            },
        };
        if let Some(oid) = oid {
            self.hub.watch_ci(
                self.tabs[i].path.clone(),
                slug,
                token,
                branch,
                oid.to_string(),
            );
        }
    }

    fn hub_info(&self, i: usize) -> hub::RepoInfo {
        let tab = &self.tabs[i];
        let refs = &tab.refs;
        let head = refs.locals.iter().find(|b| b.is_head);
        let is_gh = |r: &String| {
            refs.remote_urls
                .get(r)
                .and_then(|u| crate::github::repo_slug(u))
                .is_some()
        };
        let upstream_remote = head
            .and_then(|b| b.upstream.as_deref())
            .and_then(|u| {
                refs.remote_names
                    .iter()
                    .find(|r| u.starts_with(&format!("{r}/")))
                    .cloned()
            })
            .filter(is_gh);
        let remote = upstream_remote
            .or_else(|| {
                refs.remote_names
                    .iter()
                    .find(|r| *r == "origin" && is_gh(r))
                    .cloned()
            })
            .or_else(|| refs.remote_names.iter().find(|r| is_gh(r)).cloned());
        let url = remote.as_ref().and_then(|r| refs.remote_urls.get(r));
        let gh_remote = remote.clone();
        #[allow(unused_mut)]
        let mut token = url.and_then(|u| self.github.token_for(u));
        #[cfg(debug_assertions)]
        if self.demo_token {
            token.get_or_insert_with(|| "demo".into());
        }
        #[allow(unused_mut)]
        let mut slug = url.and_then(|u| crate::github::repo_slug(u));
        // dev only: demos show made-up pull requests for a repository without GitHub
        #[cfg(debug_assertions)]
        if self.demo_token && slug.is_none() && self.navui.demo_github {
            slug = Some(format!("example/{}", tab.name));
        }
        hub::RepoInfo {
            path: tab.path.clone(),
            login: url.and_then(|u| self.github.login_for(u)),
            slug,
            token,
            remote: remote.or_else(|| refs.remote_names.first().cloned()),
            branch: if refs.head_detached || tab.repo.is_head_unborn() {
                None
            } else {
                refs.head_name.clone()
            },
            has_upstream: head.is_some_and(|b| b.upstream.is_some()),
            ahead: head.map_or(0, |b| b.ahead),
            remote_branches: refs.remotes.iter().map(|r| r.name.clone()).collect(),
            locals: refs
                .locals
                .iter()
                .map(|b| hub::LocalInfo {
                    name: b.name.clone(),
                    pushed: gh_remote.as_ref().is_some_and(|rem| {
                        refs.remotes
                            .iter()
                            .any(|r| &r.remote == rem && r.branch == b.name && r.target == b.target)
                    }),
                })
                .collect(),
            team_base: tab.team().and_then(|t| t.pr_base.clone()),
            team_reviewers: tab
                .team()
                .map(|t| t.pr_reviewers.clone())
                .unwrap_or_default(),
            team_labels: tab.team().map(|t| t.pr_labels.clone()).unwrap_or_default(),
        }
    }

    fn apply_hub_actions(&mut self, acts: Vec<hub::HubAction>, actions: &mut Vec<Action>) {
        for a in acts {
            match a {
                hub::HubAction::CheckoutPr { number, remote } => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let exists = tab
                            .refs
                            .locals
                            .iter()
                            .any(|b| b.name == format!("pr/{number}"));
                        actions.push(Action::Run(Op::CheckoutPr {
                            remote,
                            number,
                            exists,
                        }));
                    }
                }
                hub::HubAction::StartAgent { prompt } => actions.push(Action::NewAgentTask(prompt)),
                hub::HubAction::StartAgentOn {
                    prompt,
                    remote,
                    branch,
                    pr,
                } => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let (id, dir) = (tab.id, tab.path.clone());
                        let target = agents::PushTarget { remote, branch, pr };
                        // fetch first so the chat starts from the branch as it is on GitHub
                        self.enqueue_then(
                            Some(id),
                            dir.clone(),
                            Op::Fetch,
                            AfterJob::AgentOn(dir, prompt, target),
                        );
                    }
                }
                hub::HubAction::PushThenCreate {
                    remote,
                    branch,
                    commit,
                    pr,
                } => {
                    let tab_id = self.tabs.iter().find(|t| t.path == pr.repo).map(|t| t.id);
                    let op = match commit {
                        Some((worktree, message)) => Op::AgentPush {
                            worktree: worktree.display().to_string(),
                            branch,
                            remote,
                            message,
                            commit_first: true,
                            dest: None,
                        },
                        None => Op::Push {
                            set_upstream: Some((remote, branch)),
                            force: false,
                        },
                    };
                    let dir = pr.repo.clone();
                    self.enqueue_then(tab_id, dir, op, AfterJob::CreatePr(pr));
                }
                hub::HubAction::Notify(text, ok) => self.notify(text, ok),
                hub::HubAction::SignIn => self.github.open_signin(),
                hub::HubAction::AddRemote => actions.push(Action::AddRemote),
                hub::HubAction::Fetch => actions.push(Action::Run(Op::Fetch)),
                hub::HubAction::Run(op) => actions.push(Action::Run(op)),
            }
        }
    }

    /// Watch the active tab's files (a save refreshes Changes; a commit / checkout made outside
    /// FoxLayers refreshes History too). Other tabs refresh when selected.
    fn watch_files(&mut self, ctx: &egui::Context) {
        let active = if self.show_launcher {
            usize::MAX
        } else {
            self.active
        };
        let busy = self.running.is_some() || !self.queue.is_empty();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i != active {
                t.watch = None;
                continue;
            }
            if t.watch.is_none() {
                t.watch = crate::watch::Watcher::new(&t.path, ctx);
            }
            // our own git jobs refresh the tab when they finish; keep the change until then
            if busy {
                continue;
            }
            let Some(change) = t.watch.as_mut().and_then(|w| w.poll()) else {
                continue;
            };
            t.reload_fast();
            if change == crate::watch::Change::Git {
                t.start_history_load(Some(ctx));
            }
            ctx.request_repaint();
        }
    }

    /// Commit / push guard: what's about to go out → a confirm dialog when something looks wrong.
    fn guard_check(&self, op: &Op) -> Option<Dialog> {
        let tab = self.tabs.get(self.active)?;
        let repo = &tab.repo.repo;
        let head = || repo.head().ok().and_then(|h| h.target());
        let mut protected: Vec<&str> = self
            .protected_branches
            .split(',')
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .collect();
        if let Some(t) = tab.team() {
            protected.extend(t.protected.iter().map(String::as_str));
        }
        let mut found = Vec::new();
        let mut push_to = None;
        // the team's commit message rule
        if let (Op::Commit { message, .. }, Some(t)) = (op, tab.team()) {
            if let Some(problem) = t.check_message(message) {
                found.push(crate::guard::Finding {
                    what: problem,
                    path: String::new(),
                    line: None,
                    severe: false,
                });
            }
        }
        let action = match op {
            Op::Commit { push, .. } => {
                if self.guard_on {
                    found = crate::guard::scan_staged(repo);
                    if let (true, Some(h)) = (*push, head()) {
                        found.extend(crate::guard::scan_unpushed(repo, h));
                    }
                }
                if *push {
                    push_to = tab.refs.head_name.clone();
                    "Commit and push"
                } else {
                    "Commit"
                }
            }
            Op::Push { .. } | Op::Sync { push: true, .. } => {
                if let (true, Some(h)) = (self.guard_on, head()) {
                    found = crate::guard::scan_unpushed(repo, h);
                }
                push_to = tab.refs.head_name.clone();
                if matches!(op, Op::Sync { .. }) {
                    "Sync"
                } else {
                    "Push"
                }
            }
            Op::PushTo {
                local,
                remote_branch,
                ..
            } => {
                let tip = repo
                    .find_reference(&format!("refs/heads/{local}"))
                    .ok()
                    .and_then(|r| r.target());
                if let (true, Some(t)) = (self.guard_on, tip) {
                    found = crate::guard::scan_unpushed(repo, t);
                }
                push_to = Some(remote_branch.clone());
                "Push"
            }
            _ => return None,
        };
        if let Some(b) =
            push_to.filter(|b| protected.iter().any(|p| crate::guard::branch_matches(p, b)))
        {
            found.push(crate::guard::Finding {
                what: format!("Pushing straight to the protected branch {b}"),
                path: String::new(),
                line: None,
                severe: false,
            });
        }
        if found.is_empty() {
            return None;
        }
        let severe = found.iter().any(|f| f.severe);
        Some(Dialog::Confirm {
            title: if severe {
                "Possible secret or blocked file".into()
            } else {
                "Check before you go on".into()
            },
            text: crate::guard::report(&found, action),
            op: op.clone(),
            danger: true,
        })
    }

    fn open_add_remote(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let taken = &tab.refs.remote_names;
        let name = ["origin", "upstream", "github"]
            .into_iter()
            .find(|n| !taken.iter().any(|t| t == n))
            .unwrap_or("remote")
            .to_string();
        let branch = (!tab.repo.is_head_unborn())
            .then(|| tab.refs.head_name.clone())
            .flatten()
            .filter(|_| !tab.refs.head_detached);
        self.dialog = Some(Dialog::AddRemote {
            name,
            url: String::new(),
            fetch: true,
            github: self.github.login().is_some(),
            form: PublishForm {
                owner: self.github.login().unwrap_or_default().to_string(),
                repo: github::sanitize_repo_name(&tab.name),
                description: String::new(),
                private: true,
                push: branch.is_some(),
                branch,
                busy: None,
                error: None,
            },
        });
    }

    /// A "Create on GitHub" request finished: add the remote (and push) or show the error.
    fn poll_publish(&mut self) {
        for (tag, res) in self.github.take_created() {
            let Some(p) = self.publish.take_if(|p| p.tag == tag) else {
                continue;
            };
            match res {
                Ok(repo) => {
                    self.enqueue(
                        Some(p.tab_id),
                        p.dir.clone(),
                        JobKind::Op(Op::RemoteAdd {
                            name: p.remote.clone(),
                            url: repo.clone_url.clone(),
                            fetch: false,
                        }),
                    );
                    if let Some(branch) = p.push_branch {
                        self.enqueue(
                            Some(p.tab_id),
                            p.dir.clone(),
                            JobKind::Op(Op::Push {
                                set_upstream: Some((p.remote.clone(), branch)),
                                force: false,
                            }),
                        );
                    }
                    if matches!(&self.dialog, Some(Dialog::AddRemote { form, .. }) if form.busy == Some(tag))
                    {
                        self.dialog = None;
                    }
                    self.notify(
                        format!(
                            "Created {} on GitHub and added it as '{}'",
                            repo.full_name, p.remote
                        ),
                        true,
                    );
                }
                Err(e) => {
                    if let Some(Dialog::AddRemote { form, .. }) = &mut self.dialog {
                        if form.busy == Some(tag) {
                            form.busy = None;
                            form.error = Some(e);
                            continue;
                        }
                    }
                    self.notify(
                        format!("Could not create the GitHub repository: {e}"),
                        false,
                    );
                }
            }
        }
    }

    fn pick_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("Open Git repository")
            .pick_folder()
        {
            self.open_repo(&dir);
        }
    }

    fn init_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("Create new repository in folder")
            .pick_folder()
        {
            match git::init_repo(&dir) {
                Ok(()) => self.open_repo(&dir),
                Err(e) => self.notify(format!("git init failed: {e}"), false),
            }
        }
    }

    // ------------------------------------------------------------------ UI

    /// The Repository / app menu (☰ in the Source control toolbar, the fox in the top bar).
    fn repo_menu(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.set_min_width(250.0);
        if ui
            .button(format!("Open…   ({})", theme::shortcut("O")))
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
        if ui.button("New repository (git init)…").clicked() {
            ui.close();
            self.init_folder();
        }
        if ui
            .add_enabled(
                !self.tabs.is_empty() && !self.show_launcher,
                egui::Button::new("Add remote…"),
            )
            .clicked()
        {
            ui.close();
            self.open_add_remote();
        }
        if ui
            .button(format!("Projects…   ({})", theme::shortcut("T")))
            .clicked()
        {
            ui.close();
            self.open_launcher();
        }
        if ui.button("Dashboard").clicked() {
            ui.close();
            self.open_launcher();
            self.launcher.mode = LauncherMode::Overview;
        }
        if self.tabs.get(self.active).is_some() && !self.show_launcher {
            ui.separator();
            let undo = self.undo_plan();
            if ui
                .add_enabled(
                    undo.is_some(),
                    egui::Button::new(match &undo {
                        Some(p) => format!("↶ {}   ({})", p.label, theme::shortcut("Z")),
                        None => "↶ Nothing to undo".into(),
                    }),
                )
                .clicked()
            {
                ui.close();
                actions.push(Action::Undo);
            }
            if ui.button("Undo history…").clicked() {
                ui.close();
                actions.push(Action::UndoHistory);
            }
            self.bw_repo_menu(ui, actions);
        }
        if let Some(tab) = self.tabs.get(self.active).filter(|_| !self.show_launcher) {
            let dir = tab.path.clone();
            ui.separator();
            let editor = crate::desktop::editor()
                .map(|e| format!("Open in {}", e.0))
                .unwrap_or_else(|| "Open in editor".into());
            if ui.button(editor).clicked() {
                ui.close();
                if let Err(e) = crate::desktop::open_in_editor(&dir, None, None) {
                    actions.push(Action::Notify(e, false));
                }
            }
            if ui.button("Open in Terminal app").clicked() {
                ui.close();
                if let Err(e) = crate::desktop::open_terminal_app(&dir) {
                    actions.push(Action::Notify(e, false));
                }
            }
            crate::repotools::repo_menu(ui, tab, actions);
        }
        self.wc_repo_menu(ui, actions);
        ui.separator();
        if ui
            .button("Git console — every command FoxLayers runs")
            .clicked()
        {
            ui.close();
            self.show_log = true;
        }
        if ui
            .add_enabled(
                self.fetch_rx.is_none(),
                egui::Button::new("Fetch all open projects now"),
            )
            .clicked()
        {
            ui.close();
            let ctx = ui.ctx().clone();
            self.start_fetch_all(&ctx, true);
        }
        ui.menu_button("Auto-fetch", |ui| {
            ui.label(RichText::new("Fetch every open project in the background").weak());
            for (m, label) in [
                (0, "Off"),
                (5, "Every 5 minutes"),
                (10, "Every 10 minutes"),
                (15, "Every 15 minutes"),
                (30, "Every 30 minutes"),
            ] {
                if ui.radio(self.auto_fetch_min == m, label).clicked() {
                    self.auto_fetch_min = m;
                    self.last_auto_fetch = Instant::now();
                    ui.close();
                }
            }
        });
        ui.separator();
        ui.label(RichText::new("Recent").weak());
        let mut open = None;
        for r in tabs::sorted_projects(&self.projects).iter().take(12) {
            if ui.button(format!("{}   {}", r.name(), r.path)).clicked() {
                open = Some(r.path.clone());
                ui.close();
            }
        }
        if let Some(r) = open {
            self.open_repo(Path::new(&r));
        }
        ui.separator();
        if ui
            .button(if self.dark {
                "☀  Light theme"
            } else {
                "🌙  Dark theme"
            })
            .clicked()
        {
            self.dark = !self.dark;
            self.theme_system = false;
            self.apply_theme(ui.ctx());
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(update::enabled(), egui::Button::new("Check for updates…"))
            .clicked()
        {
            ui.close();
            let ctx = ui.ctx().clone();
            self.start_update_check(&ctx, true);
        }
        if ui
            .button(format!("Settings…   ({})", theme::shortcut(",")))
            .clicked()
        {
            ui.close();
            self.settings.open = true;
        }
        if ui.button("About FoxLayers").clicked() {
            ui.close();
            self.show_about = true;
        }
    }

    // ------------------------------------------------------- credentials

    fn poll_ask(&mut self) {
        let Some(rx) = &self.ask_rx else { return };
        while let Ok(req) = rx.try_recv() {
            if let Some(v) = self.cred_cache.get(&req.prompt) {
                let v = v.clone();
                req.answer(Some(v));
            } else if req.background {
                // never interrupt the user for automatic fetches
                req.answer(None);
            } else {
                if self.ask_queue.is_empty() {
                    self.ask_input.clear();
                    self.ask_focus = true;
                }
                self.ask_queue.push_back(req);
            }
        }
    }

    fn credential_dialog(&mut self, ctx: &egui::Context) {
        let Some(req) = self.ask_queue.front() else {
            return;
        };
        let secret = req.is_secret();
        let prompt = req.prompt.clone();
        let mut submit = false;
        let mut cancel = false;
        let lower = prompt.to_lowercase();
        let is_github =
            lower.contains("github.com") || lower.contains("gitlab") || lower.contains("bitbucket");
        let is_yes_no = lower.contains("(yes/no");

        egui::Modal::new(egui::Id::unique("credential_prompt")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("🔑").size(22.0));
                ui.heading(if is_yes_no { "Confirm connection" } else { "Sign in to remote" });
            });
            ui.add_space(6.0);
            ui.label(RichText::new(prompt.trim_end_matches(':').trim()).strong());
            ui.add_space(6.0);
            let edit = egui::TextEdit::singleline(&mut self.ask_input)
                .password(secret)
                .desired_width(f32::INFINITY)
                .hint_text(if is_yes_no { "yes / no" } else if secret { "password or token" } else { "username" });
            let r = ui.add(edit);
            if self.ask_focus {
                r.request_focus();
                self.ask_focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            if secret && is_github {
                ui.label(
                    RichText::new("GitHub / GitLab / Bitbucket need a personal access token here, not your account password.")
                        .small()
                        .weak(),
                );
            }
            if !is_yes_no {
                ui.checkbox(&mut self.ask_remember, "Remember until FoxLayers is closed (memory only, never written to disk)");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("  OK  ").strong()).clicked() {
                    submit = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                if self.ask_queue.len() > 1 {
                    ui.label(RichText::new(format!("{} more prompt(s) waiting", self.ask_queue.len() - 1)).weak());
                }
            });
        });

        if submit || cancel {
            let req = self.ask_queue.pop_front().unwrap();
            if submit {
                let value = std::mem::take(&mut self.ask_input);
                if self.ask_remember && !is_yes_no {
                    self.cred_cache.insert(req.prompt.clone(), value.clone());
                }
                req.answer(Some(value));
            } else {
                self.ask_input.clear();
                req.answer(None);
            }
            self.ask_focus = true;
        }
    }

    // -------------------------------------------------------- auto-fetch

    fn start_fetch_all(&mut self, ctx: &egui::Context, manual: bool) {
        if self.fetch_rx.is_some() {
            return;
        }
        let targets: Vec<(u64, PathBuf)> = self
            .tabs
            .iter()
            .filter(|t| !t.refs.remote_names.is_empty())
            .map(|t| (t.id, t.path.clone()))
            .collect();
        self.last_auto_fetch = Instant::now();
        if targets.is_empty() {
            if manual {
                self.notify("No open project has a remote to fetch from".into(), true);
            }
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let args: Vec<String> = ["fetch", "--all", "--prune", "--quiet"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            for (id, path) in targets {
                let out = git::run_git_ext(&path, &args, None, !manual);
                let _ = tx.send(FetchMsg::Tab {
                    id,
                    ok: out.ok,
                    text: out.text,
                });
                ctx.request_repaint();
            }
            let _ = tx.send(FetchMsg::Done);
            ctx.request_repaint();
        });
        self.fetch_rx = Some(rx);
        self.fetch_manual = manual;
        if manual {
            self.running = Some("Fetching all projects".into());
        }
    }

    fn poll_fetch(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.fetch_rx else { return };
        let mut msgs = Vec::new();
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                FetchMsg::Tab { id, ok, text } => {
                    let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
                        continue;
                    };
                    let before = tab.head_branch().map(|b| b.behind).unwrap_or(0);
                    tab.reload_fast();
                    tab.start_history_load(Some(ctx));
                    tab.last_fetch = Some(Instant::now());
                    let after = tab.head_branch().map(|b| b.behind).unwrap_or(0);
                    let name = tab.name.clone();
                    let upstream = tab
                        .head_branch()
                        .and_then(|b| b.upstream.clone())
                        .unwrap_or_default();
                    if !ok || self.fetch_manual {
                        self.log.push(LogEntry {
                            when: chrono::Local::now().format("%H:%M:%S").to_string(),
                            title: format!(
                                "{} fetch {name}",
                                if self.fetch_manual { "Manual" } else { "Auto" }
                            ),
                            ok,
                            repo: name.clone(),
                            text: if text.is_empty() {
                                "$ git fetch --all --prune".into()
                            } else {
                                text.clone()
                            },
                        });
                    }
                    if after > before {
                        self.notify(
                            format!(
                                "{name}: {} new commit(s) on {upstream} — Pull to update",
                                after - before
                            ),
                            true,
                        );
                    } else if !ok && self.fetch_manual {
                        let first = text
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("failed")
                            .to_string();
                        self.notify(format!("Fetch {name} failed: {first}"), false);
                    }
                    if !ok && looks_like_auth_failure(&text) && self.fetch_manual {
                        self.cred_cache.clear();
                    }
                }
                FetchMsg::Done => {
                    self.fetch_rx = None;
                    if self.fetch_manual {
                        self.running = None;
                        self.fetch_manual = false;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ tabs

    fn open_launcher(&mut self) {
        self.github.invalidate_local();
        self.show_launcher = true;
        self.show_home = false;
        self.launcher.focus_search = true;
        self.launcher.query.clear();
        self.launcher.selected = 0;
        self.launcher.branches.clear(); // re-read branches
        self.scroll_to_active = true;
    }

    fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|t| t.id)
    }

    fn set_active_id(&mut self, id: Option<u64>) {
        if let Some(i) = id.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = i;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        if self.tabs.is_empty() {
            // nothing open any more: open or clone one
            self.show_home = false;
            self.show_launcher = true;
        }
    }

    fn select_tab(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            self.show_launcher = false;
            self.show_home = false;
            self.scroll_to_active = true;
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let keep = if i == self.active {
            // like a browser: activate the tab to the right, else the one to the left
            self.tabs
                .get(i + 1)
                .or_else(|| i.checked_sub(1).and_then(|j| self.tabs.get(j)))
                .map(|t| t.id)
        } else {
            self.active_id()
        };
        self.tabs.remove(i);
        self.set_active_id(keep);
    }

    fn tab_colors(&self) -> Vec<Color32> {
        let paths: Vec<String> = self
            .tabs
            .iter()
            .map(|t| t.path.display().to_string())
            .collect();
        tabs::assign_colors(&paths)
    }

    fn tab_infos(&self) -> Vec<TabInfo> {
        let colors = self.tab_colors();
        self.tabs
            .iter()
            .zip(colors)
            .map(|(t, color)| {
                let head = t.head_branch();
                TabInfo {
                    color,
                    name: t.name.clone(),
                    path: t.path.display().to_string(),
                    branch: t.refs.head_name.clone().map(|b| {
                        if t.refs.head_detached {
                            "detached".to_string()
                        } else {
                            b
                        }
                    }),
                    changes: t.status.staged.len() + t.status.unstaged.len(),
                    ahead: head.map(|b| b.ahead).unwrap_or(0),
                    behind: head.map(|b| b.behind).unwrap_or(0),
                    busy: t.is_loading() || self.running_tab == Some(t.id),
                    conflict: t
                        .status
                        .unstaged
                        .iter()
                        .any(|f| f.kind == git::ChangeKind::Conflicted),
                    fetched: t.last_fetch.map(|at| {
                        let m = at.elapsed().as_secs() / 60;
                        if m == 0 {
                            "just now".to_string()
                        } else {
                            format!("{m} min ago")
                        }
                    }),
                }
            })
            .collect()
    }

    fn tab_strip_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let infos = self.tab_infos();
        let projects = self.projects.clone();
        let pinned = move |path: &str| projects.iter().any(|p| p.path == path && p.pinned);
        let events = tabs::tab_strip(
            ui,
            &infos,
            tabs::StripState {
                active: (!self.tabs.is_empty() && !self.show_home).then_some(self.active),
                launcher_active: self.show_launcher,
                drag: &mut self.drag_tab,
                scroll_to_active: &mut self.scroll_to_active,
                pinned: &pinned,
            },
        );
        for e in events {
            match e {
                TabEvent::Select(i) => self.select_tab(i),
                TabEvent::Close(i) => self.close_tab(i),
                TabEvent::CloseOthers(i) => {
                    if let Some(t) = self.tabs.get(i) {
                        let id = t.id;
                        self.tabs.retain(|t| t.id == id);
                        self.set_active_id(Some(id));
                        self.show_launcher = false;
                    }
                }
                TabEvent::CloseRight(i) => {
                    let keep = self.active_id();
                    self.tabs.truncate(i + 1);
                    self.set_active_id(keep);
                    if self.active > i {
                        self.active = i;
                    }
                }
                TabEvent::Move { from, to } => {
                    if from < self.tabs.len() && to < self.tabs.len() {
                        let keep = self.active_id();
                        let t = self.tabs.remove(from);
                        self.tabs.insert(to, t);
                        self.set_active_id(keep);
                    }
                }
                TabEvent::Refresh(i) => {
                    if let Some(t) = self.tabs.get_mut(i) {
                        t.reload_fast();
                        t.start_history_load(Some(ctx));
                    }
                }
                TabEvent::Reveal(i) => {
                    if let Some(t) = self.tabs.get(i) {
                        tabs::reveal_in_file_manager(&t.path);
                    }
                }
                TabEvent::TogglePin(i) => {
                    if let Some(t) = self.tabs.get(i) {
                        let path = t.path.display().to_string();
                        self.toggle_pin(&path);
                    }
                }
                TabEvent::OpenLauncher => self.open_launcher(),
                TabEvent::CloseLauncher => {
                    self.show_launcher = false;
                    self.scroll_to_active = true;
                }
            }
        }
    }

    fn toggle_pin(&mut self, path: &str) {
        match self.projects.iter_mut().find(|p| p.path == path) {
            Some(p) => p.pinned = !p.pinned,
            None => self.projects.push(Project {
                path: path.to_string(),
                pinned: true,
                last_opened: chrono::Utc::now().timestamp(),
            }),
        }
    }

    fn launcher_ui(&mut self, ui: &mut egui::Ui) {
        let open: Vec<String> = self
            .tabs
            .iter()
            .map(|t| t.path.display().to_string())
            .collect();
        self.launcher.scanning = self.scan_rx.is_some();
        let colors = self.tab_colors();
        let mut remote_events = Vec::new();
        let mut dash_events = Vec::new();
        let mut inbox_events = Vec::new();
        let linear_repos = self.linear_repos();
        let clickup_repos = self.clickup_repos();
        let clickup_agents = crate::clickup::AgentChoice {
            installed: self.agents.installed_kinds(),
            last_kind: self.agents.last_kind,
            last_models: self.agents.last_models.clone(),
        };
        let dash = (self.launcher.mode == LauncherMode::Overview).then(|| self.dashboard_cards());
        #[allow(unused_mut)]
        let mut signed_in = self.github.login().is_some();
        #[cfg(debug_assertions)]
        {
            signed_in |= self.demo_token;
        }
        let github = std::cell::RefCell::new(&mut self.github);
        let projects = &self.projects;
        let inbox = &mut self.inbox;
        let (linear, mut linear_events) = (&mut self.linear, Vec::new());
        let clickup = &mut self.clickup;
        let events = tabs::launcher(
            ui,
            &mut self.launcher,
            projects,
            &open,
            &colors,
            tabs::LauncherPages {
                remote: &mut |ui, query| {
                    remote_events.extend(github.borrow_mut().remote_page(ui, query, projects))
                },
                overview: &mut |ui| {
                    if let Some((cards, others)) = &dash {
                        dashboard::ui(ui, cards, others, &mut dash_events);
                    }
                },
                inbox: &mut |ui| {
                    match crate::linear::inbox_switch(ui) {
                        1 => return linear_events.extend(linear.ui(ui, &linear_repos)),
                        2 => return clickup.ui(ui, &clickup_repos, &clickup_agents),
                        _ => {}
                    }
                    let mut local =
                        |slug: &str| github.borrow_mut().local_path(slug, projects).is_some();
                    inbox_events.extend(inbox.ui(ui, signed_in, &mut local));
                },
            },
        );
        self.apply_linear_events(linear_events);
        let cu_events = self.clickup.take_events();
        self.apply_clickup_events(cu_events);
        for e in inbox_events {
            match e {
                crate::inbox::Event::Open {
                    repo,
                    number,
                    is_pr,
                } => self.open_inbox_item(&repo, number, is_pr),
                crate::inbox::Event::Clone { repo } => {
                    let name = repo.rsplit('/').next().unwrap_or(&repo).to_string();
                    self.dialog = Some(Dialog::Clone {
                        url: format!("https://github.com/{repo}.git"),
                        parent: self.clone_parent.clone(),
                        name,
                    });
                }
                crate::inbox::Event::SignIn => self.github.open_signin(),
            }
        }
        for e in dash_events {
            match e {
                dashboard::DashEvent::Open(i, v) => {
                    if let Some(t) = self.tabs.get_mut(i) {
                        t.view = v;
                    }
                    self.select_tab(i);
                }
                dashboard::DashEvent::Chat(repo, id) => {
                    let i = if repo.as_os_str().is_empty() {
                        Some(self.active)
                    } else {
                        self.open_repo(&repo);
                        self.tabs.iter().position(|t| t.path == repo)
                    };
                    if let Some(t) = i.and_then(|i| self.tabs.get_mut(i)) {
                        t.view = View::Agents;
                        t.agent_chat = Some(id);
                    }
                }
                dashboard::DashEvent::FetchAll => {
                    let ctx = ui.ctx().clone();
                    self.start_fetch_all(&ctx, true);
                }
            }
        }
        for e in remote_events {
            match e {
                RemoteEvent::Clone { url, name } => {
                    self.dialog = Some(Dialog::Clone {
                        url,
                        parent: self.clone_parent.clone(),
                        name,
                    })
                }
                RemoteEvent::Open(path) => {
                    if let Some(i) = self
                        .tabs
                        .iter()
                        .position(|t| t.path.display().to_string() == path)
                    {
                        self.select_tab(i);
                    } else {
                        self.open_repo(Path::new(&path));
                    }
                }
                RemoteEvent::SignIn => self.github.open_signin(),
            }
        }
        for e in events {
            match e {
                LauncherEvent::Open(path) => {
                    if let Some(i) = self
                        .tabs
                        .iter()
                        .position(|t| t.path.display().to_string() == path)
                    {
                        self.select_tab(i);
                    } else {
                        self.open_repo(Path::new(&path));
                    }
                }
                LauncherEvent::OpenMany(paths) => {
                    for p in paths {
                        self.open_repo_quiet(Path::new(&p));
                    }
                }
                LauncherEvent::Remove(path) => self.projects.retain(|p| p.path != path),
                LauncherEvent::TogglePin(path) => self.toggle_pin(&path),
                LauncherEvent::PickFolder => self.pick_folder(),
                LauncherEvent::Clone => {
                    self.dialog = Some(Dialog::Clone {
                        url: String::new(),
                        parent: self.clone_parent.clone(),
                        name: String::new(),
                    })
                }
                LauncherEvent::Init => self.init_folder(),
                LauncherEvent::Scan => {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title("Scan a folder for Git repositories")
                        .pick_folder()
                    {
                        let (tx, rx) = channel();
                        let ctx = ui.ctx().clone();
                        std::thread::spawn(move || {
                            let found = tabs::scan_for_repos(&dir, 4, 500);
                            let _ = tx.send(found);
                            ctx.request_repaint();
                        });
                        self.scan_rx = Some(rx);
                    }
                }
            }
        }
    }

    fn poll_scan(&mut self) {
        let Some(rx) = &self.scan_rx else { return };
        if let Ok(found) = rx.try_recv() {
            self.scan_rx = None;
            let mut added = 0;
            for p in found {
                // Store the same canonical form that Repo::open uses (workdir with trailing slash)
                let path = Repo::open(&p)
                    .map(|r| r.workdir.display().to_string())
                    .unwrap_or_else(|_| p.display().to_string());
                if !self.projects.iter().any(|x| x.path == path) {
                    self.projects.push(Project {
                        path,
                        pinned: false,
                        last_opened: 0,
                    });
                    added += 1;
                }
            }
            self.notify(format!("Scan finished: {added} new project(s) added"), true);
        }
    }

    fn log_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_log;
        let repo = self
            .tabs
            .get(self.active)
            .filter(|_| !self.show_launcher)
            .map(|t| (t.id, t.path.clone(), t.name.clone()));
        let mut run: Option<Vec<String>> = None;
        let mut error: Option<String> = None;
        egui::Window::new("Git console")
            .open(&mut open)
            .default_size([760.0, 460.0])
            .show(ctx, |ui| {
                let p = theme::pal(ui);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.console_filter)
                            .hint_text("🔍  Filter")
                            .desired_width(220.0),
                    );
                    if ui.button("Clear").clicked() {
                        self.log.clear();
                    }
                    ui.label(
                        RichText::new("Every git command FoxLayers runs, with its output.")
                            .small()
                            .color(p.faint),
                    );
                });
                ui.separator();
                let q = self.console_filter.trim().to_lowercase();
                let input_h = 34.0;
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink(false)
                    .max_height(ui.available_height() - input_h)
                    .show(ui, |ui| {
                        for (i, entry) in self.log.iter().enumerate() {
                            if !q.is_empty()
                                && !entry.title.to_lowercase().contains(&q)
                                && !entry.text.to_lowercase().contains(&q)
                                && !entry.repo.to_lowercase().contains(&q)
                            {
                                continue;
                            }
                            let color = if entry.ok { p.green } else { p.red };
                            let head = RichText::new(format!(
                                "{} {}  {}{}",
                                if entry.ok { "✔" } else { "✖" },
                                entry.when,
                                entry.title,
                                if entry.repo.is_empty() {
                                    String::new()
                                } else {
                                    format!("  · {}", entry.repo)
                                }
                            ))
                            .color(color);
                            egui::CollapsingHeader::new(head)
                                .id_salt(("console", i, &entry.when))
                                .default_open(!entry.ok || i + 1 == self.log.len())
                                .show(ui, |ui| {
                                    let text = if entry.text.len() > 200_000 {
                                        format!(
                                            "{}\n… (cut)",
                                            &entry.text[..entry.text.floor_char_boundary(200_000)]
                                        )
                                    } else {
                                        entry.text.clone()
                                    };
                                    ui.horizontal(|ui| {
                                        if ui.small_button("Copy").clicked() {
                                            ui.ctx().copy_text(entry.text.clone());
                                        }
                                    });
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text).monospace().size(12.0),
                                        )
                                        .selectable(true),
                                    );
                                });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("git")
                            .monospace()
                            .strong()
                            .color(p.accent_hover),
                    );
                    let r = ui.add_enabled(
                        repo.is_some(),
                        egui::TextEdit::singleline(&mut self.console_input)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(match &repo {
                                Some((_, _, name)) => {
                                    format!("status, log --oneline -5 … (runs in {name})")
                                }
                                None => "Open a project first".into(),
                            })
                            .desired_width(f32::INFINITY),
                    );
                    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                        if let Some(last) = self.console_history.last() {
                            self.console_input = last.clone();
                        }
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let line = self
                            .console_input
                            .trim()
                            .trim_start_matches("git ")
                            .to_string();
                        if !line.is_empty() {
                            match git::split_args(&line) {
                                Ok(args) => {
                                    self.console_history.push(line);
                                    self.console_input.clear();
                                    run = Some(args);
                                }
                                Err(e) => error = Some(e),
                            }
                        }
                        r.request_focus();
                    }
                });
            });
        self.show_log = open;
        if let Some(e) = error {
            self.notify(e, false);
        }
        if let (Some(args), Some((id, path, _))) = (run, repo) {
            self.enqueue(Some(id), path, JobKind::Op(Op::Raw(args)));
        }
    }

    fn cleanup_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.cleanup else {
            return;
        };
        let Some(ops) = c.ui(ctx) else {
            return;
        };
        let repo = c.repo.clone();
        self.cleanup = None;
        let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
        for op in ops {
            self.remember_deleted(&op);
            self.enqueue(tab_id, repo.clone(), JobKind::Op(op));
        }
    }

    fn rebase_window(&mut self, ctx: &egui::Context) {
        let Some(ed) = &mut self.rebase else {
            return;
        };
        let Some(result) = ed.ui(ctx) else {
            return;
        };
        let repo = ed.repo.clone();
        self.rebase = None;
        let Some(op) = result else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.path == repo) else {
            return;
        };
        // rewriting commits a remote already has → say so first
        let pushed = match &op {
            Op::RebaseInteractive { todo, .. } => todo
                .lines()
                .filter_map(|l| l.split_whitespace().nth(1))
                .filter_map(|sha| git2::Oid::from_str(sha).ok())
                .any(|o| crate::undo::on_remote(&tab.repo.repo, o)),
            _ => false,
        };
        if pushed {
            self.dialog = Some(Dialog::Confirm {
                title: "Rewrite pushed commits?".into(),
                text: "Some of these commits are already on the remote. After the rebase, \
                       pushing needs --force (with lease), and anyone who has them must \
                       rebase too."
                    .into(),
                op,
                danger: true,
            });
        } else {
            let id = tab.id;
            self.enqueue(Some(id), repo, JobKind::Op(op));
        }
    }

    fn undo_window(&mut self, ctx: &egui::Context) {
        let Some(h) = &mut self.undo_history else {
            return;
        };
        let Some(todo) = h.ui(ctx) else {
            return;
        };
        let repo = h.repo.clone();
        self.undo_history = None;
        if self.tabs.get(self.active).is_none_or(|t| t.path != repo) {
            return;
        }
        match todo {
            Some(crate::undo::HistoryTodo::Run(op, what)) => {
                let branch = self.tabs[self.active]
                    .refs
                    .head_name
                    .clone()
                    .unwrap_or_else(|| "HEAD".into());
                self.dialog = Some(Dialog::Confirm {
                    title: format!("Move {branch} back to “{what}”?"),
                    text: "git reset --keep — commits after it leave the branch (Undo history \
                           still has them); uncommitted changes are kept, or it stops."
                        .into(),
                    op,
                    danger: true,
                });
            }
            Some(crate::undo::HistoryTodo::NewBranch(sha)) => {
                self.dialog = Some(Dialog::NewBranch {
                    name: String::new(),
                    start_label: sha[..7].to_string(),
                    start: Some(sha),
                    checkout: false,
                });
            }
            None => {}
        }
    }

    /// Branch deletions are remembered (name → tip) so Undo can bring them back.
    fn remember_deleted(&mut self, op: &Op) {
        let names: Vec<String> = match op {
            Op::DeleteBranch { name, .. } => vec![name.clone()],
            Op::DeleteBranches(names) => names.clone(),
            _ => return,
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let list: Vec<(String, String)> = names
            .iter()
            .filter_map(|n| {
                let b = tab.refs.locals.iter().find(|b| &b.name == n)?;
                Some((n.clone(), b.target?.to_string()))
            })
            .collect();
        if !list.is_empty() {
            self.deleted_branches
                .push((tab.path.clone(), list, chrono::Utc::now().timestamp()));
            if self.deleted_branches.len() > 50 {
                self.deleted_branches.remove(0);
            }
        }
    }

    /// What Undo would do now: the newest of the reflog's last entry and a branch deletion.
    fn undo_plan(&self) -> Option<crate::undo::Plan> {
        let tab = self.tabs.get(self.active).filter(|_| !self.show_launcher)?;
        let repo = &tab.repo.repo;
        let reflog = repo.head().ok().and_then(|h| h.target()).and_then(|head| {
            crate::undo::plan(&crate::undo::entries(repo, 50), head, |o| {
                crate::undo::on_remote(repo, o)
            })
        });
        let deleted = self
            .deleted_branches
            .iter()
            .rev()
            .find(|d| d.0 == tab.path)
            .map(|(_, list, when)| crate::undo::Plan {
                label: match list.len() {
                    1 => format!("Restore branch {}", list[0].0),
                    n => format!("Restore {n} deleted branches"),
                },
                op: Op::RestoreBranches(list.clone()),
                warn: None,
                when: *when,
            });
        match (reflog, deleted) {
            (Some(r), Some(d)) => Some(if d.when >= r.when { d } else { r }),
            (r, d) => r.or(d),
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if !matches!(self.dialog, Some(Dialog::Clone { .. })) {
            self.clone_form = None;
        }
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        let mut run: Option<Op> = None;
        let mut clone: Option<(String, PathBuf, String)> = None;
        let mut publish = false;
        let mut discard_agent: Option<(u64, PathBuf, PathBuf, String)> = None;
        let signed_in = self.github.login().is_some();
        let owners = if matches!(&dialog, Dialog::AddRemote { github: true, .. }) {
            self.github.owners()
        } else {
            Vec::new()
        };
        let remote_names: Vec<String> = self
            .tabs
            .get(self.active)
            .map(|t| t.refs.remote_names.clone())
            .unwrap_or_default();
        let valid_remote_name = |n: &str, except: Option<&str>| {
            let n = n.trim();
            !n.is_empty()
                && !n.contains(char::is_whitespace)
                && (Some(n) == except || !remote_names.iter().any(|r| r == n))
        };

        let title = match &dialog {
            Dialog::NewBranch { .. } => "New branch",
            Dialog::NewTag { .. } => "New tag",
            Dialog::Push { .. } => "Push",
            Dialog::Pull { .. } => "Pull",
            Dialog::Clone { .. } => "Clone repository",
            Dialog::Confirm { title, .. } => title.as_str(),
            Dialog::AddRemote { .. } => "Add remote",
            Dialog::DiscardAgent { .. } => "Delete chat and its work",
            Dialog::EditRemote { .. } => "Edit remote",
        }
        .to_string();

        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.set_min_width(380.0);
                let ok_label;
                let mut ok_enabled = true;
                match &mut dialog {
                    Dialog::NewBranch {
                        name,
                        start,
                        start_label,
                        checkout,
                    } => {
                        ui.label("Branch name:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY))
                            .request_focus();
                        ui.label(RichText::new(format!("Starting at: {start_label}")).weak());
                        ui.checkbox(checkout, "Checkout new branch");
                        ok_enabled = !name.trim().is_empty() && !name.contains(' ');
                        ok_label = "Create branch";
                        if ok_enabled && (enter || false) {
                            run = Some(Op::CreateBranch {
                                name: name.trim().into(),
                                start: start.clone(),
                                checkout: *checkout,
                            });
                        }
                    }
                    Dialog::NewTag { name, commit } => {
                        ui.label("Tag name:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY))
                            .request_focus();
                        ui.label(RichText::new(format!("Commit: {}", &commit[..7])).weak());
                        ok_enabled = !name.trim().is_empty() && !name.contains(' ');
                        ok_label = "Create tag";
                        if ok_enabled && enter {
                            run = Some(Op::CreateTag {
                                name: name.trim().into(),
                                commit: commit.clone(),
                            });
                        }
                    }
                    Dialog::Push {
                        remote,
                        local,
                        remote_branch,
                        set_upstream,
                        force,
                    } => {
                        let Some(tab) = self.tabs.get(self.active) else {
                            return;
                        };
                        let p = theme::pal(ui);
                        let mut changed = false;
                        egui::Grid::new("push_grid")
                            .num_columns(2)
                            .spacing([10.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Push branch:");
                                egui::ComboBox::from_id_salt("push_local")
                                    .selected_text(local.as_str())
                                    .width(280.0)
                                    .show_ui(ui, |ui| {
                                        for b in &tab.refs.locals {
                                            let label = if b.is_head {
                                                format!("{}  (current)", b.name)
                                            } else {
                                                b.name.clone()
                                            };
                                            if ui.selectable_value(local, b.name.clone(), label).clicked() {
                                                changed = true;
                                            }
                                        }
                                    });
                                ui.end_row();
                                ui.label("To remote:");
                                egui::ComboBox::from_id_salt("push_remote")
                                    .selected_text(remote.as_str())
                                    .width(280.0)
                                    .show_ui(ui, |ui| {
                                        for r in &tab.refs.remote_names {
                                            if ui.selectable_value(remote, r.clone(), r).clicked() {
                                                changed = true;
                                            }
                                        }
                                    });
                                ui.end_row();
                                ui.label("Remote branch:");
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(remote_branch).desired_width(244.0));
                                    let pick = ui.button("▾").on_hover_text("Pick a branch on the remote");
                                    egui::Popup::menu(&pick).show(|ui| {
                                        ui.set_min_width(260.0);
                                        let on_remote: Vec<&git::RemoteBranch> = tab
                                            .refs
                                            .remotes
                                            .iter()
                                            .filter(|rb| &rb.remote == remote && rb.branch != "HEAD")
                                            .collect();
                                        if on_remote.is_empty() {
                                            ui.label(RichText::new("No branches fetched from this remote yet").weak());
                                        }
                                        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                                            for rb in on_remote {
                                                if ui.selectable_label(*remote_branch == rb.branch, &rb.branch).clicked() {
                                                    *remote_branch = rb.branch.clone();
                                                    ui.close();
                                                }
                                            }
                                        });
                                    });
                                });
                                ui.end_row();
                            });
                        if changed {
                            let (rb, up) = push_target(tab, local, remote);
                            *remote_branch = rb;
                            *set_upstream = up;
                        }
                        let rb = remote_branch.trim();
                        let exists = tab.refs.remotes.iter().any(|x| &x.remote == remote && x.branch == rb);
                        if !rb.is_empty() {
                            ui.label(
                                RichText::new(if exists {
                                    format!("{local} → {remote}/{rb}")
                                } else {
                                    format!("{local} → {remote}/{rb}  (new branch on the remote)")
                                })
                                .small()
                                .color(if exists { p.subtext } else { p.green }),
                            );
                        }
                        if tab.refs.remote_names.is_empty() {
                            ui.label(
                                RichText::new("This repository has no remote yet — Repository → Add remote…")
                                    .color(p.yellow),
                            );
                        }
                        ui.add_space(4.0);
                        ui.checkbox(set_upstream, "Track this remote branch (set upstream)");
                        ui.checkbox(force, "Force push (--force-with-lease)");
                        ok_label = "Push";
                        ok_enabled = tab.refs.remote_names.iter().any(|r| r == remote)
                            && !local.trim().is_empty()
                            && !rb.is_empty()
                            && !rb.contains(char::is_whitespace);
                    }
                    Dialog::Pull { rebase } => {
                        ui.label("Pull from the tracked remote branch.");
                        ui.checkbox(rebase, "Rebase instead of merge");
                        ok_label = "Pull";
                    }
                    Dialog::Clone { url, parent, name } => {
                        ui.label("Source URL:");
                        let r = ui.add(
                            egui::TextEdit::singleline(url)
                                .hint_text("https://github.com/user/repo.git")
                                .desired_width(f32::INFINITY),
                        );
                        if r.changed() {
                            *name = repo_name_from_url(url);
                        }
                        ui.label("Destination folder:");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(parent).desired_width(300.0));
                            if ui.button("Browse…").clicked() {
                                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                    *parent = d.display().to_string();
                                }
                            }
                        });
                        ui.label("Name:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                        self.clone_form.get_or_insert_with(Default::default).ui(ui, url);
                        ok_label = "Clone";
                        ok_enabled = !url.trim().is_empty() && !name.trim().is_empty();
                    }
                    Dialog::Confirm { text, danger, op, .. } => {
                        ui.label(text.as_str());
                        if let Some(o) = crate::lfs::guard_offer(ui, self.tabs.get(self.active), op) {
                            run = Some(o);
                        }
                        ok_label = if *danger { "Yes, do it" } else { "OK" };
                    }
                    Dialog::AddRemote {
                        name,
                        url,
                        fetch,
                        github,
                        form,
                    } => {
                        if signed_in {
                            let mut idx = usize::from(*github);
                            if theme::segmented(ui, &["Enter a URL", "Create on GitHub"], &mut idx) {
                                *github = idx == 1;
                            }
                            ui.add_space(8.0);
                        }
                        if !*github {
                            ui.label("Remote name:");
                            ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                            ui.label("URL:");
                            ui.add(
                                egui::TextEdit::singleline(url)
                                    .hint_text("https://github.com/user/repo.git  or  git@github.com:user/repo.git")
                                    .desired_width(f32::INFINITY),
                            )
                            .request_focus();
                            ui.checkbox(fetch, "Fetch from it after adding");
                            if !signed_in {
                                ui.label(
                                    RichText::new("Connect GitHub (Sign in, top right) to create the repository from here.")
                                        .small()
                                        .weak(),
                                );
                            }
                            ok_label = "Add remote";
                            ok_enabled = valid_remote_name(name, None) && !url.trim().is_empty();
                        } else {
                            let busy = form.busy.is_some();
                            ui.add_enabled_ui(!busy, |ui| {
                                egui::Grid::new("publish_grid")
                                    .num_columns(2)
                                    .spacing([10.0, 8.0])
                                    .show(ui, |ui| {
                                        ui.label("Owner:");
                                        egui::ComboBox::from_id_salt("publish_owner")
                                            .selected_text(form.owner.as_str())
                                            .width(260.0)
                                            .show_ui(ui, |ui| {
                                                for o in &owners {
                                                    ui.selectable_value(&mut form.owner, o.clone(), o);
                                                }
                                            });
                                        ui.end_row();
                                        ui.label("Repository:");
                                        let r = ui.add(
                                            egui::TextEdit::singleline(&mut form.repo).desired_width(260.0),
                                        );
                                        if r.lost_focus() {
                                            form.repo = github::sanitize_repo_name(&form.repo);
                                        }
                                        ui.end_row();
                                        ui.label("Description:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut form.description)
                                                .hint_text("optional")
                                                .desired_width(260.0),
                                        );
                                        ui.end_row();
                                        ui.label("Remote name:");
                                        ui.add(egui::TextEdit::singleline(name).desired_width(260.0));
                                        ui.end_row();
                                    });
                                ui.add_space(4.0);
                                ui.checkbox(&mut form.private, "Private repository");
                                match &form.branch {
                                    Some(b) => {
                                        ui.checkbox(&mut form.push, format!("Push {b} after creating"));
                                    }
                                    None => {
                                        ui.label(
                                            RichText::new("Nothing to push yet — make a first commit, then Push.")
                                                .small()
                                                .weak(),
                                        );
                                    }
                                }
                            });
                            if busy {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(14.0));
                                    ui.label(RichText::new("Creating the repository on GitHub…").weak());
                                });
                            }
                            if let Some(e) = &form.error {
                                ui.label(RichText::new(e.as_str()).color(theme::pal(ui).red));
                                ui.label(
                                    RichText::new(
                                        "Creating repositories needs a classic token with the repo scope, \
                                         or a fine-grained token with Administration: Read and write.",
                                    )
                                    .small()
                                    .weak(),
                                );
                            }
                            ok_label = "Create & add remote";
                            ok_enabled = !busy
                                && valid_remote_name(name, None)
                                && !github::sanitize_repo_name(&form.repo).is_empty()
                                && !form.owner.is_empty();
                        }
                    }
                    Dialog::DiscardAgent { branch, .. } => {
                        ui.label(format!(
                            "Delete this chat with its copy of the project and its branch {branch}?\nIts work that isn't merged is lost. Your own folder is not touched, and ⌘K still finds the conversation."
                        ));
                        ok_label = "Delete";
                    }
                    Dialog::EditRemote {
                        original,
                        name,
                        url,
                    } => {
                        ui.label("Remote name:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                        ui.label("URL:");
                        ui.add(egui::TextEdit::singleline(url).desired_width(f32::INFINITY))
                            .request_focus();
                        ok_label = "Save";
                        ok_enabled =
                            valid_remote_name(name, Some(original.as_str())) && !url.trim().is_empty();
                    }
                }

                ui.add_space(12.0);
                let danger = matches!(
                    &dialog,
                    Dialog::Confirm { danger: true, .. } | Dialog::DiscardAgent { .. }
                );
                ui.horizontal(|ui| {
                    let p = theme::pal(ui);
                    let ok_btn =
                        egui::Button::new(RichText::new(ok_label).strong().color(p.on_accent))
                            .fill(if danger { p.red } else { p.accent })
                            .stroke(egui::Stroke::NONE)
                            .min_size(egui::vec2(0.0, 28.0));
                    if ui.add_enabled(ok_enabled, ok_btn).clicked() {
                        match &dialog {
                            Dialog::NewBranch {
                                name,
                                start,
                                checkout,
                                ..
                            } => {
                                run = Some(Op::CreateBranch {
                                    name: name.trim().into(),
                                    start: start.clone(),
                                    checkout: *checkout,
                                })
                            }
                            Dialog::NewTag { name, commit } => {
                                run = Some(Op::CreateTag {
                                    name: name.trim().into(),
                                    commit: commit.clone(),
                                })
                            }
                            Dialog::Push {
                                remote,
                                local,
                                remote_branch,
                                set_upstream,
                                force,
                            } => {
                                run = Some(Op::PushTo {
                                    remote: remote.trim().into(),
                                    local: local.trim().into(),
                                    remote_branch: remote_branch.trim().into(),
                                    set_upstream: *set_upstream,
                                    force: *force,
                                })
                            }
                            Dialog::Pull { rebase } => run = Some(Op::Pull { rebase: *rebase }),
                            Dialog::Clone { url, parent, name } => {
                                clone = Some((
                                    url.trim().into(),
                                    PathBuf::from(parent.trim()),
                                    name.trim().into(),
                                ))
                            }
                            Dialog::Confirm { op, .. } => run = Some(op.clone()),
                            Dialog::AddRemote {
                                name,
                                url,
                                fetch,
                                github,
                                ..
                            } => {
                                if *github {
                                    publish = true;
                                } else {
                                    run = Some(Op::RemoteAdd {
                                        name: name.trim().into(),
                                        url: url.trim().into(),
                                        fetch: *fetch,
                                    })
                                }
                            }
                            Dialog::EditRemote {
                                original,
                                name,
                                url,
                            } => {
                                run = Some(Op::RemoteEdit {
                                    name: original.clone(),
                                    new_name: Some(name.trim().to_string())
                                        .filter(|n| n != original),
                                    url: Some(url.trim().to_string()),
                                })
                            }
                            Dialog::DiscardAgent {
                                task,
                                repo,
                                worktree,
                                branch,
                            } => {
                                discard_agent = Some((*task, repo.clone(), worktree.clone(), branch.clone()))
                            }
                        }
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
                        .clicked()
                        || esc
                    {
                        keep = false;
                    }
                });
            });

        if let Some(op) = run {
            let guarded = if matches!(dialog, Dialog::Push { .. }) {
                self.guard_check(&op)
            } else {
                None
            };
            match guarded {
                Some(d) => {
                    dialog = d;
                    keep = true;
                }
                None => {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let (id, dir) = (tab.id, tab.path.clone());
                        self.enqueue(Some(id), dir, JobKind::Op(op));
                    }
                    keep = false;
                }
            }
        }
        if let Some((task, repo, worktree, branch)) = discard_agent {
            // a tab showing the worktree would point at a deleted folder
            if let Some(i) = self.tabs.iter().position(|t| t.path == worktree) {
                self.close_tab(i);
            }
            if worktree.exists() {
                let tab_id = self.tabs.iter().find(|t| t.path == repo).map(|t| t.id);
                self.enqueue_then(
                    tab_id,
                    repo,
                    Op::AgentCleanup {
                        worktree: worktree.display().to_string(),
                        branch,
                        delete_branch: true,
                    },
                    AfterJob::AgentDiscarded(task),
                );
            } else {
                self.agents.remove(task);
            }
            keep = false;
        }
        if publish {
            if let (Dialog::AddRemote { name, form, .. }, Some(tab)) =
                (&mut dialog, self.tabs.get(self.active))
            {
                let tag = self.next_tag;
                self.next_tag += 1;
                form.busy = Some(tag);
                form.error = None;
                self.publish = Some(PendingPublish {
                    tag,
                    tab_id: tab.id,
                    dir: tab.path.clone(),
                    remote: name.trim().to_string(),
                    push_branch: form.branch.clone().filter(|_| form.push),
                });
                let repo = github::sanitize_repo_name(&form.repo);
                self.github.create_repo(
                    tag,
                    &form.owner.clone(),
                    repo,
                    form.description.trim().to_string(),
                    form.private,
                );
            }
        }
        if let Some((url, parent, name)) = clone {
            self.github.clone_queued(&url);
            self.clone_parent = parent.display().to_string();
            let opts = self.clone_form.take().map(|f| f.opts).unwrap_or_default();
            self.enqueue(
                None,
                parent.clone(),
                JobKind::Clone {
                    url,
                    parent,
                    name,
                    opts,
                },
            );
            keep = false;
        }
        if keep {
            self.dialog = Some(dialog);
        }
    }

    fn toast_ui(&mut self, ctx: &egui::Context) {
        let Some((text, ok, at)) = &self.toast else {
            return;
        };
        let ttl = if *ok { 3.0 } else { 8.0 };
        if at.elapsed().as_secs_f32() > ttl {
            self.toast = None;
            return;
        }
        let (text, ok) = (text.clone(), *ok);
        let mut dismiss = false;
        let p = theme::palette(self.dark);
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::RIGHT_TOP, [-16.0, 88.0])
            .show(ctx, |ui| {
                let color = if ok { p.green } else { p.red };
                let r = egui::Frame::new()
                    .fill(p.raised)
                    .stroke(egui::Stroke::new(1.0, theme::alpha(color, 0.45)))
                    .corner_radius(10.0)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 16,
                        top: 10,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(440.0);
                        ui.horizontal_top(|ui| {
                            ui.label(
                                RichText::new(if ok { "✔" } else { "⚠" })
                                    .size(15.0)
                                    .color(color),
                            );
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&text).color(p.text_strong))
                                        .wrap(),
                                );
                                if !ok {
                                    ui.label(
                                        RichText::new("Click to dismiss · details in Log")
                                            .small()
                                            .color(p.faint),
                                    );
                                }
                            });
                        });
                    });
                if r.response.interact(egui::Sense::click()).clicked() {
                    dismiss = true;
                }
            });
        if dismiss {
            self.toast = None;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    /// Level 3 for a project: Changes / History, a chat or the board, GitHub, Search, Files,
    /// Tasks — with the run panel docked under it.
    fn project_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let p = theme::palette(self.dark);
        let active = self.active;
        let view = self.tabs[active].view;
        let info = (view == View::GitHub
            || view == View::FileStatus
            || (view == View::History && self.tabs[active].selected_commit.is_some()))
        .then(|| self.hub_info(active));
        // conflict radar in Changes: your files that open pull requests change too
        if view == View::FileStatus {
            let prs = info
                .as_ref()
                .map(|i| self.hub.others_prs(i))
                .unwrap_or_default();
            let remote = info.as_ref().and_then(|i| i.remote.clone());
            let tab = &mut self.tabs[active];
            tab.radar = if prs.is_empty() {
                Vec::new()
            } else {
                let head = tab.refs.head_oid;
                if tab.radar_branch.as_ref().is_none_or(|b| b.0 != head) {
                    let files = match (&remote, git2::Repository::open(&tab.path)) {
                        (Some(r), Ok(repo)) => crate::radar::branch_files(&repo, r),
                        _ => Vec::new(),
                    };
                    tab.radar_branch = Some((head, files));
                }
                let mut local: std::collections::BTreeSet<String> = tab
                    .status
                    .staged
                    .iter()
                    .chain(&tab.status.unstaged)
                    .map(|f| f.path.clone())
                    .collect();
                if let Some((_, files)) = &tab.radar_branch {
                    local.extend(files.iter().cloned());
                }
                crate::radar::overlap(&local, &prs)
            };
        }
        // CI status of the commit selected in History
        if view == View::History {
            let tab = &self.tabs[active];
            let ci = match (tab.selected_commit, &info) {
                (
                    Some(oid),
                    Some(hub::RepoInfo {
                        slug: Some(slug),
                        token: Some(token),
                        ..
                    }),
                ) => self
                    .hub
                    .commit_checks(slug, token, &oid.to_string())
                    .filter(|c| c.as_ref().is_none_or(|v| !v.is_empty()))
                    .map(|c| (oid, c)),
                _ => None,
            };
            self.tabs[active].ci = ci;
        }
        // the Git tab: Changes · History · GitHub's lists along its top
        if matches!(view, View::FileStatus | View::History | View::GitHub) {
            let ctx = ui.ctx().clone();
            if let crate::nav::model::Place::Project(_, item) = self.place(&ctx) {
                egui::Panel::top("git_nav")
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(p.base).inner_margin(egui::Margin {
                        left: 14,
                        right: 14,
                        top: 8,
                        bottom: 6,
                    }))
                    .show(ui, |ui| self.git_nav(ui, item));
            }
        }
        let tab = &mut self.tabs[active];
        // the run panel below the page
        if tab.run.open {
            let dir = tab.path.clone();
            egui::Panel::bottom("run_panel")
                .resizable(true)
                .default_size(260.0)
                .size_range(120.0..=800.0)
                .frame(theme::panel(p.crust, 8, 6))
                .show(ui, |ui| tab.run.ui(ui, &dir));
        }
        match view {
            View::GitHub => {
                let info = info.as_ref().expect("computed for the GitHub view");
                let mut acts = Vec::new();
                egui::Panel::top("gh_header")
                    .show_separator_line(false)
                    .frame(theme::panel(p.base, 28, 4))
                    .show(ui, |ui| acts = self.hub.page_header(ui, info));
                acts.extend(self.hub.sidebar(ui, info));
                acts.extend(self.hub.main(ui, info));
                self.apply_hub_actions(acts, actions);
                return;
            }
            View::Search => {
                let dir = tab.path.clone();
                let name = tab.name.clone();
                egui::Panel::top("search_header")
                    .show_separator_line(false)
                    .frame(theme::panel(p.base, 28, 4))
                    .show(ui, |ui| {
                        ui.add_space(14.0);
                        crate::look::page_header(
                            ui,
                            &format!("Code · {name}"),
                            "Search",
                            "Find text in every file of the project — click a result to open it in your editor",
                            |_| {},
                        );
                        ui.add_space(10.0);
                    });
                let tab = &mut self.tabs[active];
                tab.find.sidebar(ui, &dir);
                if let Some(e) = tab.find.main(ui, &dir) {
                    actions.push(Action::Notify(e, false));
                }
                return;
            }
            View::Files => return self.files_ui(ui),
            View::Tasks => return self.project_tasks_ui(ui),
            View::NewChat => return self.new_chat_page(ui),
            View::FileStatus | View::History => {
                // the Git tab: Changes / History and the branches, stashes, tags … on the left,
                // the page's name and the git actions above it
                if chrome::git_side_open(ui.ctx()) {
                    egui::Panel::left("git_side")
                        .resizable(true)
                        .default_size(220.0)
                        .size_range(180.0..=400.0)
                        .frame(egui::Frame::new().fill(p.mantle))
                        .show(ui, |ui| self.git_side(ui, actions));
                }
                egui::Panel::top("sc_toolbar")
                    .show_separator_line(false)
                    .frame(theme::panel(p.base, 28, 4))
                    .show(ui, |ui| self.sc_toolbar(ui, actions));
            }
            View::Agents => {}
        }
        let tab = &mut self.tabs[active];
        crate::submodule::hint_bar(ui, tab, actions);
        match tab.view {
            View::History => views::history_view(ui, tab, actions),
            View::FileStatus => views::file_status_view(ui, tab, actions),
            View::Agents => match tab.agent_chat.filter(|id| self.agents.has(*id)) {
                Some(id) => {
                    // `#` in the message box: the project's tasks
                    let picks = if self.agents.wants_tasks(id) {
                        self.task_picks(active)
                    } else {
                        Vec::new()
                    };
                    crate::agents::workbench::set_task_picks(ui.ctx(), picks);
                    // its branch on GitHub (the PR & CI tab)
                    let g = self.chat_git(active, id);
                    crate::agents::workbench::set_chat_git(ui.ctx(), g);
                    let acts = self.agents.task_view(ui, id);
                    self.apply_agent_actions(acts);
                }
                None => {
                    let repo = tab.path.clone();
                    let mut acts = Vec::new();
                    for a in self.agents.board(ui, &repo) {
                        match a {
                            agents::BoardAction::New => {
                                actions.push(Action::NewAgentTask(String::new()))
                            }
                            agents::BoardAction::Open(id) => {
                                self.tabs[active].agent_chat = Some(id)
                            }
                            agents::BoardAction::Act(x) => acts.push(x),
                        }
                    }
                    self.apply_agent_actions(acts);
                }
            },
            _ => {}
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        use egui::Key;
        // consume_key runs before any widget sees the keys, so text fields and
        // focus navigation (Tab) don't swallow the tab shortcuts.
        // Ctrl+Shift+… belongs to a focused text field / terminal on Linux and Windows
        let shell_keys = crate::nav::model::shell_keys_allowed(
            cfg!(target_os = "macos"),
            ctx.memory(|m| m.focused().is_some()),
        );
        let palette = ctx.input_mut(|i| {
            use egui::Modifiers as M;
            // ⌘K on macOS; elsewhere Ctrl+K belongs to the shell in the terminal
            (cfg!(target_os = "macos") && i.consume_key(M::COMMAND, Key::K))
                || (shell_keys && i.consume_key(M::COMMAND | M::SHIFT, Key::P))
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Comma)) {
            self.settings.open = !self.settings.open;
        }
        // ⌘⇧H Home · A AI · G Git (Changes) · U GitHub · F Search · I Tasks
        if shell_keys {
            let jump = ctx.input_mut(|i| {
                let m = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
                crate::nav::model::Jump::ALL.into_iter().find(|j| {
                    egui::Key::from_name(&j.key().to_string()).is_some_and(|k| i.consume_key(m, k))
                })
            });
            if let Some(j) = jump {
                self.jump(j, ctx);
            }
        }
        // ⌘⇧N (macOS): New chat in… — pick the project in the jump bar (before ⌘N, which
        // would take it too: egui's key match ignores Shift)
        if cfg!(target_os = "macos")
            && self.dialog.is_none()
            && !self.tabs.is_empty()
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::N)
            })
        {
            let items = self.new_chat_items();
            self.palette.open(items);
        }
        // ⌘N (Ctrl+Shift+N): New chat in the current project
        if (cfg!(target_os = "macos") || shell_keys)
            && crate::shell::new_workspace_key(ctx)
            && self.dialog.is_none()
        {
            self.new_workspace(None);
        }
        if palette {
            self.open_palette(ctx);
        }
        // ⌘Z = Undo, unless a text field / the terminal has the keyboard
        let free = ctx.memory(|m| m.focused().is_none())
            && self.dialog.is_none()
            && !self.show_launcher
            && !self.show_home
            && !self.tabs.is_empty();
        if free && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Z)) {
            actions.push(Action::Undo);
        }
        let (f5, open, new_tab, close, next, prev, num) = ctx.input_mut(|i| {
            use egui::Modifiers as M;
            let cmd = M::COMMAND;
            let ctrl_shift = M::CTRL | M::SHIFT;
            let num = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .iter()
            // ⌘⌥1–4 belong to an agent chat's inspector tabs (consume_key ignores ⌥)
            .position(|k| !i.modifiers.alt && i.consume_key(cmd, *k));
            let prev = i.consume_key(ctrl_shift, Key::Tab) || i.consume_key(cmd, Key::PageUp);
            let next = i.consume_key(M::CTRL, Key::Tab) || i.consume_key(cmd, Key::PageDown);
            (
                i.key_pressed(Key::F5),
                i.consume_key(cmd, Key::O),
                i.consume_key(cmd, Key::T),
                i.consume_key(cmd, Key::W),
                next,
                prev,
                num,
            )
        });
        if f5 {
            actions.push(Action::Refresh);
        }
        if open {
            self.pick_folder();
        }
        if new_tab {
            self.open_launcher();
        }
        if close {
            if self.show_launcher && !self.tabs.is_empty() {
                self.show_launcher = false;
            } else if !self.show_launcher && !self.show_home {
                self.close_tab(self.active);
            }
        }
        let n = self.tabs.len();
        if n > 0 {
            if next {
                self.select_tab(if self.show_launcher {
                    0
                } else {
                    (self.active + 1) % n
                });
            }
            if prev {
                self.select_tab(if self.show_launcher {
                    n - 1
                } else {
                    (self.active + n - 1) % n
                });
            }
            if let Some(k) = num {
                // Ctrl+9 = last tab, like browsers
                self.select_tab(if k == 8 { n - 1 } else { k });
            }
        }
        // Auto-refresh every open project when the window regains focus (like Sourcetree).
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.was_focused {
            for t in &mut self.tabs {
                t.reload_fast();
                t.start_history_load(Some(ctx));
            }
            self.launcher.branches.clear();
        }
        self.was_focused = focused;
    }
}

/// Dev only: `FOXGIT_SHOT` (scripted screenshot) runs keep the window hidden unless
/// `FOXGIT_SHOT_VISIBLE` is set.
#[cfg(debug_assertions)]
pub fn shot_hidden() -> bool {
    std::env::var_os("FOXGIT_SHOT").is_some() && std::env::var_os("FOXGIT_SHOT_VISIBLE").is_none()
}

impl eframe::App for FoxGitApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        self.shot_logic(ctx);
        // folders from a second launch, or dropped onto the window
        let mut open: Vec<PathBuf> = Vec::new();
        let mut wake = false;
        if let Some(rx) = &self.incoming {
            while let Ok(paths) = rx.try_recv() {
                open.extend(paths.into_iter().map(PathBuf::from));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                wake = true;
            }
        }
        // a second launch while hidden in the menu bar: the window comes back
        if wake && self.menubar.hidden {
            self.menubar.show_window(ctx);
        }
        self.menubar_logic(ctx);
        // Theme: System — follow the system's appearance as it changes
        if self.theme_system {
            if let Some(t) = ctx.system_theme() {
                let dark = t == egui::Theme::Dark;
                if dark != self.dark {
                    self.dark = dark;
                    self.apply_theme(ctx);
                }
            }
        }
        ctx.input(|i| {
            for f in &i.raw.dropped_files {
                let p = f.path();
                if p.is_dir() {
                    open.push(p.to_path_buf());
                }
            }
        });
        for p in open {
            self.open_repo(&p);
        }
        self.serve_cli(ctx);
        self.pump_jobs(ctx);
        self.poll_shell();
        if let Some(t) = self.tabs.get(self.active) {
            let path = t.path.clone();
            self.shell.prewarm(&path, ctx);
        }
        self.watch_files(ctx);
        self.poll_scan();
        self.poll_ask();
        self.poll_fetch(ctx);
        for (text, ok) in self.github.poll() {
            self.notify(text, ok);
        }
        self.poll_checks(ctx);
        self.poll_updater(ctx);
        // FoxLayers can stay open for days (in the menu bar too): look again every hour.
        if chrono::Utc::now().timestamp() - self.last_update_check > UPDATE_EVERY {
            self.start_update_check(ctx, false);
        }
        self.poll_publish();
        for (title, text) in self.usage.poll(&self.agents.profiles) {
            os_notify(
                ctx,
                &self.notify_prefs,
                &mut self.floating,
                &title,
                &text,
                None,
            );
            self.notify(text, false);
        }
        // open projects, for the automations' repository picker
        self.agents.auto.repos = self
            .tabs
            .iter()
            .map(|t| (t.path.clone(), t.name.clone()))
            .collect();
        let agents_notes = self.agents.poll();
        // a sound when a chat finishes / starts asking (from the groups, so Steps, Auto-test and
        // terminal chats ring once, when they're really done)
        self.sounds.agents(&self.agents.workspaces());
        for (text, ok, chat) in agents_notes {
            self.usage.refresh(); // a turn ended: read the limits again
                                  // an agent finished or stopped: tell the user even when FoxLayers is in the background
            os_notify(
                ctx,
                &self.notify_prefs,
                &mut self.floating,
                if ok {
                    "Agent finished"
                } else {
                    "Agent needs you"
                },
                &text,
                chat,
            );
            self.notify(text, ok);
        }
        // the agents' own hooks: "needs your input" / finished in its terminal
        for (title, text, chat) in self.agents.poll_hooks() {
            os_notify(
                ctx,
                &self.notify_prefs,
                &mut self.floating,
                &title,
                &text,
                Some(chat),
            );
            self.notify(text, true);
        }
        // a notification clicked: FoxLayers comes forward, on the chat it was about
        for c in crate::notifications::take_clicks() {
            self.menubar.show_window(ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if let crate::notifications::Click::Chat(id) = c {
                let repo = self
                    .agents
                    .workspaces()
                    .into_iter()
                    .find(|w| w.id == id)
                    .map(|w| w.repo);
                if let Some(repo) = repo {
                    self.go_chat(&repo, id, ctx);
                }
            }
        }
        let acts = self.agents.take_actions();
        if !acts.is_empty() {
            self.apply_agent_actions(acts);
        }
        for (text, ok) in self.hub.poll() {
            self.notify(text, ok);
        }
        for (text, ok) in self.linear.poll() {
            self.notify(text, ok);
        }
        self.clickup_logic();
        let tokens = self.github.tokens();
        for text in self.inbox.tick(ctx, &tokens) {
            os_notify(
                ctx,
                &self.notify_prefs,
                &mut self.floating,
                "Review requested",
                &text,
                None,
            );
            self.notify(text, true);
            self.sounds.queue(crate::sound::Event::NewWork);
        }
        for (text, ok) in self.hub.take_alerts() {
            os_notify(
                ctx,
                &self.notify_prefs,
                &mut self.floating,
                if ok { "CI passed" } else { "CI failed" },
                &text,
                None,
            );
            self.notify(text, ok);
            self.sounds.queue(crate::sound::Event::Ci);
        }
        if self.clickup.take_new_work() {
            self.sounds.queue(crate::sound::Event::NewWork);
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.floating.quiet() {
            self.sounds.silence();
        }
        self.sounds.flush(focused);
        if let Some(repo) = self.hub.take_created() {
            if let Some(i) = self.tabs.iter().position(|t| t.path == repo) {
                self.tabs[i].view = View::GitHub;
                self.tabs[i].reload_fast();
                self.select_tab(i);
            }
        }
        if self.agents.any_running() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if self.auto_fetch_min > 0 {
            let every = Duration::from_secs(self.auto_fetch_min as u64 * 60);
            let since = self.last_auto_fetch.elapsed();
            if since >= every {
                self.start_fetch_all(ctx, false);
            } else {
                ctx.request_repaint_after(every - since);
            }
        }
        let mut notes = Vec::new();
        for tab in &mut self.tabs {
            tab.poll_history();
            tab.tools.poll(ctx);
            if let Some(rx) = &tab.ai_msg {
                match rx.try_recv() {
                    Ok(Ok(msg)) => {
                        tab.commit_msg = msg;
                        tab.ai_msg = None;
                    }
                    Ok(Err(e)) => {
                        notes.push(e);
                        tab.ai_msg = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => tab.ai_msg = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                }
            }
        }
        for e in notes {
            self.notify(e, false);
        }
        if self.running.is_some() || !self.queue.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.tabs.iter().any(|t| t.is_loading()) {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        // the floating status (its window runs while the main window is hidden too)
        self.floating_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(debug_assertions)]
        self.demo_hook(&ctx);
        #[cfg(debug_assertions)]
        self.shot_hook(&ctx);
        let mut actions = Vec::new();
        self.wc_frame(&ctx);
        self.shortcuts(&ctx, &mut actions);
        // the palette takes its keys (arrows, Enter, Esc) before the views see them
        self.chat_search_feed(&ctx);
        if let Some(cmd) = self.palette.ui(&ctx) {
            self.run_cmd(cmd, &ctx, &mut actions);
        }

        // the chats as workspaces (menu, rail badges, Home), read once a frame
        #[allow(unused_mut)]
        let mut ws = self.agents.workspaces();
        #[cfg(debug_assertions)]
        self.navui.patch_demo(&mut ws);
        let p = theme::palette(self.dark);
        // the browser-style project tabs, when turned on in Settings
        if self.show_tabs {
            egui::Panel::top("tabstrip")
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.crust).inner_margin(egui::Margin {
                    left: 8,
                    right: 8,
                    top: 6,
                    bottom: 0,
                }))
                .show(ui, |ui| self.tab_strip_ui(ui, &ctx));
        }

        // connected GitHub logins, for the "GitHub account" menu on remotes in the git sidebar
        let logins = self.github.logins();
        ctx.data_mut(|d| d.insert_temp(views::github_logins_id(), logins));
        self.bw_prepare(&ctx);

        // the chat-first shell: the status bar along the whole bottom, the sidebar (projects →
        // chats), the shown project's tabs over the page
        self.keep_tabs_grouped();
        self.refresh_tab_jobs();
        let strip = if p.dark { p.crust } else { p.rail };
        let place = self.place(&ctx);
        egui::Panel::bottom("statusbar")
            .exact_size(crate::nav::STATUS_H)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(strip))
            .show(ui, |ui| self.status_bar_ui(ui, &ws, place, &mut actions));
        let place = self.place(&ctx);
        egui::Panel::left("shell_sidebar")
            .resizable(true)
            .default_size(crate::nav::SIDE_W)
            .size_range(220.0..=380.0)
            .frame(egui::Frame::new().fill(p.mantle))
            .show(ui, |ui| self.sidebar_ui(ui, &ws, place, &mut actions));
        let place = self.place(&ctx);
        let bar = egui::Panel::top("tabbar")
            .exact_size(crate::nav::TABS_H)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(strip))
            .show(ui, |ui| self.tab_bar_ui(ui, &ws, place));
        // a git job runs: a light runs along under the tab strip
        if self.running.is_some() {
            let r = bar.response.rect;
            let line = egui::Rect::from_min_max(
                egui::pos2(r.left(), r.bottom() - 2.0),
                egui::pos2(r.right(), r.bottom()),
            );
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("job_line"),
            ));
            job_line(&painter, line, p.accent_hover, ctx.input(|i| i.time));
            ctx.request_repaint();
        }
        self.git_missing_banner(ui);

        // level 3: what the menu picked
        let place = self.place(&ctx);
        self.remember_place(place);
        use crate::nav::model::{HomeItem, Item, Place};
        self.clickup.set_project(match place {
            Place::Project(i, Item::Tasks) => Some(self.tabs[i].path.clone()),
            _ => None,
        });
        match place {
            Place::Projects => {
                egui::CentralPanel::default().show(ui, |ui| self.launcher_ui(ui));
            }
            Place::Home(_) if self.show_launcher => {
                egui::CentralPanel::default().show(ui, |ui| self.launcher_ui(ui));
            }
            Place::Home(h) if h.chat_filter().is_some() => {
                let looks = self.project_looks();
                let only = h.chat_filter().flatten();
                if let Some((repo, id)) = crate::nav::board::page(ui, &ws, only, &looks) {
                    self.go_chat(&repo, id, &ctx);
                }
            }
            Place::Home(HomeItem::Dashboard) => self.mission_ui(ui, &ws, &ctx),
            Place::Home(HomeItem::Automations) if !self.tabs.is_empty() => {
                crate::agents::automations::set_page_open(&ctx, true);
                let repo = self.tabs[self.active].path.clone();
                let _ = self.agents.board(ui, &repo);
            }
            Place::Home(_) => self.home_ui(ui, &ws),
            Place::Project(..) => self.project_page(ui, &mut actions),
        }
        // a chat started from the New task dialog: show it in its repository's tab
        if let Some((repo, id)) = self.agents.opened.take() {
            if let Some(i) = self.tabs.iter().position(|t| t.path == repo) {
                if self.tabs[i].view == View::NewChat {
                    // the New chat page started it: the chat takes the page's tab
                    let key = self.tabs[i].path.display().to_string();
                    self.nav.entry(&key).replace(
                        crate::nav::model::Tab::NewChat,
                        crate::nav::model::Tab::Chat(id),
                    );
                }
                self.tabs[i].view = View::Agents;
                // several runs at once: the board shows them side by side
                self.tabs[i].agent_chat =
                    (!std::mem::take(&mut self.agents.show_board)).then_some(id);
                self.select_tab(i);
            }
        }

        self.apply_actions(actions, &ctx);
        self.dialogs(&ctx);
        self.cleanup_window(&ctx);
        self.undo_window(&ctx);
        self.rebase_window(&ctx);
        self.wc_windows(&ctx);
        self.bw_windows(&ctx);
        self.file_hist.retain_mut(|f| f.ui(&ctx));
        self.browse_compare_windows(&ctx);
        self.chat_search_window(&ctx);
        if self.show_log {
            self.log_window(&ctx);
        }
        self.about_window(&ctx);
        self.agents.dialog_ui(&ctx);
        self.usage.window(&ctx);
        let acts = self.hub.create_dialog(&ctx);
        let mut more = Vec::new();
        self.apply_hub_actions(acts, &mut more);
        self.settings_window(&ctx, &mut more);
        if !self.show_launcher {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                crate::repotools::windows(&ctx, tab, &mut more);
                crate::rewrite::window(&ctx, tab, &mut more);
                crate::absorb::window(&ctx, tab, &mut more);
                crate::bisect::window(&ctx, tab, &mut more);
                if let Some((text, ok)) = crate::editor::window(&ctx, tab) {
                    self.notify(text, ok);
                }
            }
        }
        self.apply_actions(more, &ctx);
        self.github.dialog_ui(&ctx);
        self.credential_dialog(&ctx);
        self.update_confirm_ui(&ctx);
        self.update_offer_ui(&ctx);
        self.toast_ui(&ctx);
        self.popover_ui(&ctx, &ws);
        // the floating status' panel / bubble / chat window (windows are made in a pass only)
        self.floating_windows(&ctx);
        #[cfg(debug_assertions)]
        self.floating_demo(&ctx);
        // the chats' Preview browsers go where they were drawn (hidden under egui's windows)
        crate::browser::sync(frame, &ctx);
    }

    /// A downloaded update installs once FoxLayers has quit.
    /// macOS: windows clear to transparent (the floating status capsule); the main window
    /// is covered by its panels, the others by their frames.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if cfg!(target_os = "macos") {
            [0.0; 4]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if matches!(self.updater.stage, update::Stage::Ready(_)) {
            let _ = self.updater.install_now(false);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let saved = Saved {
            open_tabs: self
                .tabs
                .iter()
                .map(|t| t.path.display().to_string())
                .collect(),
            active: self.active,
            recent: Vec::new(),
            projects: self.projects.clone(),
            dark: Some(self.dark),
            look: LOOK,
            theme_system: Some(self.theme_system),
            compact: self.compact,
            auto_fetch_min: Some(self.auto_fetch_min),
            guard: Some(self.guard_on),
            protected_branches: Some(self.protected_branches.clone()),
            github_login: self.github.saved_active(),
            github_accounts: self.github.saved_logins(),
            clone_parent: Some(self.clone_parent.clone()),
            last_update_check: self.last_update_check,
            agent_tasks: self.agents.saved(),
            last_agent: Some(self.agents.last_kind),
            agent_models: self.agents.last_models.clone(),
            editor: self.editor_pref.clone(),
            terminal_font: Some(self.term_font),
            agent_mode: self.agents.last_mode,
            agent_profiles: self.agents.profiles.clone(),
            snippets: self.agents.snippets.clone(),
            agent_repos: self.agents.repo_cfg.clone().into_iter().collect(),
            agent_drafts: self.agents.drafts.clone(),
            auto_update: Some(self.auto_update),
            skip_version: self.skip_version.clone(),
            menu_bar: Some(self.keep_running),
            wc: self.wc.saved.clone(),
            diff: crate::diffopts::get(),
            graph_prefs: crate::histfilter::saved(),
            changes_tree: crate::filetree::tree_mode(),
            custom_agents: agents::custom::list(),
            automations: self.agents.auto.list.clone(),
            linear: self.linear.account.clone(),
            clickup: self.clickup.config_to_save(),
            show_project_tabs: self.show_tabs,
            nav: self.nav.clone(),
            sounds: self.sounds.prefs.clone(),
            notifications: self.notify_prefs.clone(),
            floating: self.floating.saved.clone(),
        };
        eframe::set_value(storage, STORAGE_KEY, &saved);
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Seconds between update checks while FoxLayers runs, and how recent a check may be for a start
/// not to look again.
const UPDATE_EVERY: i64 = 3600;
const UPDATE_RECHECK_ON_START: i64 = 10 * 60;

/// The title bar's update pill: (line icon, label, hover text, download progress 0…1). The new
/// version shows in a chip of its own beside the label.
fn update_button_text(
    stage: &update::Stage,
    v: &str,
    install: &update::Install,
) -> (&'static str, String, String, Option<f32>) {
    use update::Stage;
    let from = format!("You have {} — FoxLayers {v} is out.", update::VERSION);
    match stage {
        Stage::Downloading { done, total } => {
            let frac = (*total > 0).then(|| *done as f32 / *total as f32);
            (
                "download",
                match frac {
                    Some(f) => format!("Downloading {}%", (f * 100.0) as u32),
                    None => "Downloading…".into(),
                },
                format!("{from}\nDownloading and checking it in the background."),
                frac,
            )
        }
        Stage::Ready(_) => (
            "upload",
            "Restart to update".into(),
            format!(
                "{from}\nIt's downloaded and checked. Restart now, or it installs by itself when \
                 you quit FoxLayers."
            ),
            None,
        ),
        Stage::Installing => ("upload", "Updating…".into(), from, None),
        Stage::Failed(e) => (
            "upload",
            "Update".into(),
            format!("{from}\nAutomatic update failed: {e}\nClick to open the download page."),
            None,
        ),
        Stage::Idle => match install {
            update::Install::Manual(why) => (
                "upload",
                "Update".into(),
                format!("{from}\nOpen the download page ({why})."),
                None,
            ),
            _ => (
                "upload",
                "Update".into(),
                format!("{from}\nClick to download and install it."),
                None,
            ),
        },
    }
}

fn update_status_text(stage: &update::Stage, v: &str) -> String {
    match stage {
        update::Stage::Downloading { .. } => format!("Downloading FoxLayers {v}…"),
        update::Stage::Ready(_) => format!("FoxLayers {v} is ready — click Restart to update"),
        update::Stage::Installing => "Installing the update…".into(),
        _ => format!("FoxLayers {v} is available"),
    }
}

/// A system notification (a click opens `chat`) + a Dock bounce — while FoxLayers isn't the
/// focused window, or also then with Settings → Notifications → Also while FoxLayers is in front.
fn os_notify(
    ctx: &egui::Context,
    prefs: &crate::notifications::Prefs,
    float: &mut floating::Floating,
    title: &str,
    body: &str,
    chat: Option<u64>,
) {
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
    if !prefs.on || (focused && !prefs.in_front) {
        return;
    }
    // the floating status shows it as a speech bubble instead
    if float.note(title, body, chat) {
        ctx.request_repaint();
        return;
    }
    crate::notifications::send(title, body, chat);
    if !focused {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }
}

/// Open THIRD-PARTY-LICENSES.txt shipped next to the program (or the copy in the source tree).
fn open_licenses(ctx: &egui::Context) {
    const NAME: &str = "THIRD-PARTY-LICENSES.txt";
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = &exe_dir {
        candidates.push(d.join("../Resources").join(NAME)); // macOS .app
        candidates.push(d.join(NAME)); // Windows / Linux archives
    }
    candidates.push(PathBuf::from("/usr/share/doc/foxgit").join(NAME)); // .deb
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(NAME)); // dev build
    match candidates.into_iter().find(|p| p.exists()) {
        Some(p) => tabs::reveal_in_file_manager(&p),
        None => {
            if let Some(url) = update::repo_url() {
                ctx.open_url(egui::OpenUrl::new_tab(format!("{url}/blob/main/{NAME}")));
            }
        }
    }
}

pub fn push_dialog_for(tab: &RepoTab) -> Dialog {
    let local = tab
        .head_branch()
        .map(|b| b.name.clone())
        .unwrap_or_default();
    let remote = tab
        .head_branch()
        .and_then(|b| b.upstream.as_deref())
        .and_then(|u| upstream_remote(&tab.refs.remote_names, u))
        .or_else(|| {
            tab.refs
                .remote_names
                .iter()
                .find(|r| *r == "origin")
                .cloned()
        })
        .or_else(|| tab.refs.remote_names.first().cloned())
        .unwrap_or_else(|| "origin".into());
    let (remote_branch, set_upstream) = push_target(tab, &local, &remote);
    Dialog::Push {
        remote,
        local,
        remote_branch,
        set_upstream,
        force: false,
    }
}

/// The remote of an upstream like `origin/feature/x` (remote names may contain `/`).
fn upstream_remote(remotes: &[String], upstream: &str) -> Option<String> {
    remotes
        .iter()
        .filter(|r| upstream.starts_with(&format!("{r}/")))
        .max_by_key(|r| r.len())
        .cloned()
}

/// Default remote branch for pushing `local` to `remote`: its upstream there, else the same
/// name; and whether to set the upstream (only when the branch has none yet).
fn push_target(tab: &RepoTab, local: &str, remote: &str) -> (String, bool) {
    let up = tab
        .refs
        .locals
        .iter()
        .find(|b| b.name == local)
        .and_then(|b| b.upstream.clone());
    match up {
        Some(u) => match u.strip_prefix(&format!("{remote}/")) {
            Some(rb) => (rb.to_string(), false),
            None => (local.to_string(), false),
        },
        None => (local.to_string(), true),
    }
}

fn looks_like_auth_failure(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "authentication failed",
        "could not read username",
        "could not read password",
        "permission denied",
        "invalid username or password",
        "403",
        "401",
    ]
    .iter()
    .any(|k| t.contains(k))
}

fn dirs_home() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default()
}

fn repo_name_from_url(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::repo_name_from_url;

    /// State saved before ClickUp existed still loads, with every write-back choice on.
    #[test]
    fn saved_state_from_older_versions_still_loads() {
        let old =
            serde_json::json!({"open_tabs": ["/r"], "active": 0, "dark": true, "linear": "Mali"});
        let s: super::Saved = serde_json::from_value(old).expect("old saved state loads");
        assert_eq!(s.clickup, crate::clickup::Config::default());
        assert!(s.clickup.move_status && s.clickup.tick && s.clickup.comment);
        assert_eq!(s.linear.as_deref(), Some("Mali"));
        // the workspace shell: no project tab strip unless turned on
        assert!(!s.show_project_tabs);
        // sounds: on, with the defaults (CI off)
        assert_eq!(s.sounds, crate::sound::Prefs::default());
        // system notifications: on, not while FoxLayers is in front
        assert_eq!(s.notifications, crate::notifications::Prefs::default());
        // the floating status: on, at the bottom right
        assert_eq!(s.floating, super::floating::FloatSaved::default());
        assert!(s.floating.on && s.floating.pos.is_none());
        // the theme: older saves (look < 2) follow the system once — nothing saved yet
        assert_eq!(s.theme_system, None);
        assert!(s.look < super::LOOK);
    }

    #[test]
    fn repo_names() {
        assert_eq!(repo_name_from_url("https://github.com/a/b.git"), "b");
        assert_eq!(
            repo_name_from_url("git@github.com:a/my-repo.git"),
            "my-repo"
        );
        assert_eq!(repo_name_from_url("https://x.org/a/c/"), "c");
    }
}
