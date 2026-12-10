//! GitHub inside FoxLayers: pull requests (list, conversation, files, checks, review, merge, close,
//! checkout, create) and issues (list, conversation, comment, close, hand to an AI agent), GitHub
//! Actions (`actions.rs`), plus the CI checks of the commit selected in History.

mod actions;
mod releases;
mod review;
mod stack;

use crate::github::{self, Check, CheckState, Comment, Issue, Pull, PullFile, Review};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const LIST_TTL: Duration = Duration::from_secs(90);
const MAX_PATCH_LINES: usize = 1500;

/// What the GitHub view needs to know about the repository of the active tab.
pub struct RepoInfo {
    pub path: PathBuf,
    /// GitHub login of the account used for this remote.
    pub login: Option<String>,
    /// `owner/name` of the GitHub remote, if any.
    pub slug: Option<String>,
    pub remote: Option<String>,
    pub token: Option<String>,
    pub branch: Option<String>,
    pub has_upstream: bool,
    pub ahead: usize,
    /// Remote branches (for a new pull request's base).
    pub remote_branches: Vec<String>,
    /// Local branches (a new pull request can come from one; it's pushed first when needed).
    pub locals: Vec<LocalInfo>,
    /// Pull request defaults from the team config (`.foxgit.yml`).
    pub team_base: Option<String>,
    pub team_reviewers: Vec<String>,
    pub team_labels: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct LocalInfo {
    pub name: String,
    /// The branch of the same name on the GitHub remote points at the same commit.
    pub pushed: bool,
}

/// One choice in the "From" list of a new pull request.
#[derive(Clone, Debug, PartialEq)]
struct HeadOpt {
    name: String,
    /// Exists on the remote.
    on_remote: bool,
    /// Local commits the remote doesn't have yet: push before creating.
    push: bool,
}

#[derive(Clone)]
pub struct NewPr {
    pub repo: PathBuf,
    pub slug: String,
    pub token: String,
    pub title: String,
    pub body: String,
    pub head: String,
    pub base: String,
    pub draft: bool,
    pub reviewers: Vec<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub milestone: Option<u64>,
}

pub enum HubAction {
    CheckoutPr {
        number: u64,
        remote: String,
    },
    StartAgent {
        prompt: String,
    },
    /// An agent chat on an existing branch of the remote that pushes back onto it.
    StartAgentOn {
        prompt: String,
        remote: String,
        branch: String,
        pr: Option<u64>,
    },
    /// Push the branch first (committing an agent's worktree if `commit` is set), then create the PR.
    PushThenCreate {
        remote: String,
        branch: String,
        commit: Option<(PathBuf, String)>,
        pr: Box<NewPr>,
    },
    Notify(String, bool),
    SignIn,
    AddRemote,
    /// Fetch the remote (a release made a tag on GitHub).
    Fetch,
    /// Run a git operation (already confirmed).
    Run(crate::git::Op),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ListKind {
    #[default]
    Pulls,
    Issues,
    Actions,
    Releases,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum DetailTab {
    #[default]
    Conversation,
    Files,
    Checks,
}

struct Loadable<T> {
    value: Option<T>,
    loading: bool,
    error: Option<String>,
    at: Option<Instant>,
}

impl<T> Default for Loadable<T> {
    fn default() -> Self {
        Self {
            value: None,
            loading: false,
            error: None,
            at: None,
        }
    }
}

impl<T> Loadable<T> {
    fn stale(&self) -> bool {
        !self.loading && self.error.is_none() && self.at.is_none_or(|t| t.elapsed() > LIST_TTL)
    }
}

#[derive(Default)]
struct Detail {
    pull: Option<Pull>,
    issue: Option<Issue>,
    files: Option<Vec<PullFile>>,
    comments: Vec<Comment>,
    reviews: Vec<Review>,
    checks: Option<Vec<Check>>,
    threads: Option<Vec<github::Thread>>,
    /// A merged pull request under this one whose commits its branch still has (stacks).
    below: Option<Pull>,
    loading: bool,
    error: Option<String>,
    loaded: bool,
}

#[derive(Default)]
struct RepoHub {
    kind: ListKind,
    closed: bool,
    pulls: Loadable<Vec<Pull>>,
    issues: Loadable<Vec<Issue>>,
    selected: Option<u64>,
    details: HashMap<u64, Detail>,
    tab: DetailTab,
    comment: String,
    busy: Option<String>,
    filter: String,
    open_files: HashMap<String, bool>,
    /// GitHub's default branch (asked once).
    default_branch: Option<String>,
    asked_default: bool,
    /// People, labels, milestones and open issues (for a new pull request).
    meta: Loadable<github::PrMeta>,
    /// Inline review on the Files tab.
    review: review::ReviewState,
    /// Open pull requests and their files (conflict radar).
    pr_files: Loadable<Vec<github::PrFiles>>,
    /// A restack waiting for the user's OK.
    stack_plan: Option<stack::Plan>,
}

struct DetailData {
    pull: Option<Pull>,
    issue: Option<Issue>,
    files: Option<Vec<PullFile>>,
    comments: Vec<Comment>,
    reviews: Vec<Review>,
    checks: Option<Vec<Check>>,
    threads: Option<Vec<github::Thread>>,
    below: Option<Pull>,
}

enum Msg {
    Pulls {
        repo: PathBuf,
        closed: bool,
        result: Result<Vec<Pull>, String>,
    },
    Issues {
        repo: PathBuf,
        closed: bool,
        result: Result<Vec<Issue>, String>,
    },
    Detail {
        repo: PathBuf,
        n: u64,
        result: Result<Box<DetailData>, String>,
    },
    Done {
        repo: PathBuf,
        n: Option<u64>,
        result: Result<String, String>,
    },
    Checks {
        sha: String,
        result: Result<Vec<Check>, String>,
    },
    Created {
        repo: PathBuf,
        result: Result<Box<Pull>, String>,
        /// Reviewers / labels … that couldn't be set.
        warning: Option<String>,
    },
    Meta {
        repo: PathBuf,
        result: Result<github::PrMeta, String>,
    },
    DefaultBranch {
        repo: PathBuf,
        name: String,
    },
    Actions(actions::Event),
    Releases(releases::Event),
    PrFiles {
        repo: PathBuf,
        result: Result<Vec<github::PrFiles>, String>,
    },
}

struct CreateForm {
    repo: PathBuf,
    slug: String,
    token: String,
    remote: String,
    head: String,
    needs_push: bool,
    commit: Option<(PathBuf, String)>,
    title: String,
    body: String,
    base: String,
    /// Every branch on the remote (the "Into" list is this minus the head).
    remote_branches: Vec<String>,
    /// The "From" list; empty when the head is fixed (an agent's branch).
    heads: Vec<HeadOpt>,
    head_filter: String,
    base_filter: String,
    /// The base is this open pull request's branch (a stack) → (number, branch).
    stacked: Option<(u64, String)>,
    /// The title still follows the head branch (not typed by hand).
    title_auto: bool,
    focus: bool,
    /// The base was guessed (not picked); GitHub's default branch replaces it when known.
    base_auto: bool,
    /// The repository's default branch, once known.
    default_branch: Option<String>,
    login: Option<String>,
    /// Description tab: Write or Preview.
    preview: bool,
    reviewers: Vec<String>,
    assignees: Vec<String>,
    labels: Vec<String>,
    milestone: Option<u64>,
    pick_filter: String,
    /// Fill title / description from the commits and the template, like GitHub.
    prefill: bool,
    body_auto: bool,
    templates: Vec<(String, String)>,
    template: Option<usize>,
    /// (head, base) → commits / files / mergeable.
    compare: Option<(String, String, Result<crate::prform::Compare, String>)>,
    show_commits: bool,
    show_files: bool,
    /// Claude Code, for "✨ Suggest".
    claude: Option<PathBuf>,
    /// A suggestion being written.
    ai: Option<Receiver<Result<(String, String), String>>>,
    ai_error: Option<String>,
}

/// GitHub mode's lists, as the project menu names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Pulls,
    Issues,
    Actions,
    /// Actions runs of the current branch.
    Ci,
    Releases,
}

/// The counts next to the project menu's GitHub items (None = not read yet).
#[derive(Clone, Debug, Default)]
pub struct MenuCounts {
    pub prs: Option<usize>,
    pub issues: Option<usize>,
    pub running: usize,
    pub release: Option<String>,
}

pub struct Hub {
    repos: HashMap<PathBuf, RepoHub>,
    commit_checks: HashMap<String, Loadable<Vec<Check>>>,
    create: Option<CreateForm>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    notes: Vec<(String, bool)>,
    created: Option<PathBuf>,
    /// Pull requests created from FoxLayers: (repository, head branch, URL) — for ClickUp's
    /// comment on the tasks of that branch.
    opened_prs: Vec<(PathBuf, String, String)>,
    actions: actions::Actions,
    releases: releases::Releases,
}

fn spawn(tx: &Sender<Msg>, ctx: &egui::Context, job: impl FnOnce() -> Msg + Send + 'static) {
    let (tx, ctx) = (tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tx.send(job());
        ctx.request_repaint();
    });
}

fn err(e: github::ApiError) -> String {
    e.to_string()
}

impl Hub {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        Self {
            repos: HashMap::new(),
            commit_checks: HashMap::new(),
            create: None,
            rx,
            ctx: ctx.clone(),
            notes: Vec::new(),
            created: None,
            opened_prs: Vec::new(),
            actions: actions::Actions::new(tx.clone(), ctx.clone()),
            releases: releases::Releases::new(tx.clone(), ctx.clone()),
            tx,
        }
    }

    // ------------------------------------------------------------------ background results

    pub fn poll(&mut self) -> Vec<(String, bool)> {
        self.actions.tick();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Actions(e) => self.actions.on_event(e, &mut self.notes),
                Msg::Releases(e) => self.releases.on_event(e, &mut self.notes),
                Msg::PrFiles { repo, result } => {
                    set(&mut self.repos.entry(repo).or_default().pr_files, result);
                }
                Msg::Pulls {
                    repo,
                    closed,
                    result,
                } => {
                    let rh = self.repos.entry(repo).or_default();
                    if rh.closed == closed {
                        set(&mut rh.pulls, result);
                    }
                }
                Msg::Issues {
                    repo,
                    closed,
                    result,
                } => {
                    let rh = self.repos.entry(repo).or_default();
                    if rh.closed == closed {
                        set(&mut rh.issues, result);
                    }
                }
                Msg::Detail { repo, n, result } => {
                    let d = self
                        .repos
                        .entry(repo)
                        .or_default()
                        .details
                        .entry(n)
                        .or_default();
                    d.loading = false;
                    d.loaded = true;
                    match result {
                        Ok(x) => {
                            d.pull = x.pull;
                            d.issue = x.issue;
                            d.files = x.files;
                            d.comments = x.comments;
                            d.reviews = x.reviews;
                            d.checks = x.checks;
                            d.threads = x.threads;
                            d.below = x.below;
                            d.error = None;
                        }
                        Err(e) => d.error = Some(e),
                    }
                }
                Msg::Done { repo, n, result } => {
                    let rh = self.repos.entry(repo).or_default();
                    rh.busy = None;
                    match result {
                        Ok(text) => {
                            rh.comment.clear();
                            rh.review.clear();
                            rh.pulls.at = None;
                            rh.issues.at = None;
                            if let Some(n) = n {
                                rh.details.remove(&n);
                            }
                            self.notes.push((text, true));
                        }
                        Err(e) => self.notes.push((e, false)),
                    }
                }
                Msg::DefaultBranch { repo, name } => {
                    if let Some(f) = self.create.as_mut().filter(|f| f.repo == repo) {
                        if f.base_auto && f.head != name {
                            f.base = name.clone();
                        }
                        f.default_branch = Some(name.clone());
                    }
                    self.repos.entry(repo).or_default().default_branch = Some(name);
                }
                Msg::Checks { sha, result } => {
                    set(self.commit_checks.entry(sha).or_default(), result);
                }
                Msg::Meta { repo, result } => {
                    set(&mut self.repos.entry(repo).or_default().meta, result);
                }
                Msg::Created {
                    repo,
                    result,
                    warning,
                } => match result {
                    Ok(pr) => {
                        let rh = self.repos.entry(repo.clone()).or_default();
                        rh.kind = ListKind::Pulls;
                        rh.closed = false;
                        rh.pulls.at = None;
                        rh.selected = Some(pr.number);
                        rh.tab = DetailTab::Conversation;
                        self.opened_prs.push((
                            repo.clone(),
                            pr.head.ref_name.clone(),
                            pr.html_url.clone(),
                        ));
                        self.created = Some(repo);
                        self.notes.push(match warning {
                            None => (
                                format!("Created pull request #{} — {}", pr.number, pr.title),
                                true,
                            ),
                            Some(w) => (
                                format!("Created pull request #{}, but {w}", pr.number),
                                false,
                            ),
                        });
                    }
                    Err(e) => {
                        if let Some(f) = &mut self.create {
                            f.focus = false;
                        }
                        self.notes
                            .push((format!("Could not create the pull request: {e}"), false));
                    }
                },
            }
        }
        std::mem::take(&mut self.notes)
    }

    /// CI checks of a commit: `Some(None)` while loading, `None` when GitHub doesn't know the
    /// commit (not pushed) or the call failed. Running checks are re-polled every 20 s.
    pub fn commit_checks(
        &mut self,
        slug: &str,
        token: &str,
        sha: &str,
    ) -> Option<Option<Vec<Check>>> {
        let l = self.commit_checks.entry(sha.to_string()).or_default();
        if l.error.is_some() {
            return None;
        }
        let pending = l
            .value
            .as_ref()
            .is_some_and(|v| v.iter().any(|c| c.state == CheckState::Pending));
        let due = l.value.is_none()
            || (pending && l.at.is_some_and(|t| t.elapsed() > Duration::from_secs(20)));
        if due && !l.loading {
            l.loading = true;
            let (slug, token, sha2) = (slug.to_string(), token.to_string(), sha.to_string());
            spawn(&self.tx, &self.ctx, move || Msg::Checks {
                result: github::checks(&token, &slug, &sha2).map_err(err),
                sha: sha2,
            });
        }
        if pending {
            self.ctx.request_repaint_after(Duration::from_secs(5));
        }
        Some(l.value.clone())
    }

    /// Open pull requests other than the current branch's, with the files they change
    /// (refreshed every 10 minutes) — for the conflict radar in Changes.
    pub fn others_prs(&mut self, info: &RepoInfo) -> Vec<github::PrFiles> {
        let (Some(slug), Some(token)) = (&info.slug, &info.token) else {
            return Vec::new();
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        let l = &mut rh.pr_files;
        if !l.loading && l.at.is_none_or(|t| t.elapsed() > Duration::from_secs(600)) {
            l.loading = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            spawn(&self.tx, &self.ctx, move || Msg::PrFiles {
                result: github::open_pr_files(&token, &slug).map_err(err),
                repo,
            });
        }
        l.value
            .iter()
            .flatten()
            .filter(|p| Some(&p.head) != info.branch.as_ref())
            .cloned()
            .collect()
    }

    /// CI of a watched push ended: (text, passed).
    pub fn take_alerts(&mut self) -> Vec<(String, bool)> {
        self.actions.take_alerts()
    }

    /// Watch the GitHub Actions runs of a pushed commit (`take_alerts` says when they end).
    pub fn watch_ci(
        &mut self,
        repo: PathBuf,
        slug: String,
        token: String,
        branch: String,
        sha: String,
    ) {
        self.actions.watch(repo, slug, token, branch, sha);
    }

    /// Show a pull request or issue (from the inbox).
    pub fn open_item(&mut self, repo: &std::path::Path, number: u64, is_pr: bool) {
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        rh.kind = if is_pr {
            ListKind::Pulls
        } else {
            ListKind::Issues
        };
        if rh.closed {
            rh.closed = false;
            rh.pulls = Loadable::default();
            rh.issues = Loadable::default();
        }
        rh.selected = Some(number);
        rh.tab = DetailTab::Conversation;
        rh.details.remove(&number);
    }

    /// GitHub mode → Actions.
    pub fn show_releases(&mut self, repo: &std::path::Path) {
        self.repos.entry(repo.to_path_buf()).or_default().kind = ListKind::Releases;
    }

    pub fn show_actions(&mut self, repo: &std::path::Path) {
        self.repos.entry(repo.to_path_buf()).or_default().kind = ListKind::Actions;
    }

    /// Show a workflow run (and job) in GitHub mode → Actions.
    pub fn open_run(&mut self, repo: &std::path::Path, run: u64, job: Option<u64>) {
        self.repos.entry(repo.to_path_buf()).or_default().kind = ListKind::Actions;
        self.actions.open_run(repo, run, job);
    }

    /// What the project menu shows next to GitHub's items (and loads the open pull requests and
    /// issues when `load` — the GitHub group is open — on a thread, at most every few minutes).
    pub fn menu_counts(&mut self, info: &RepoInfo, load: bool) -> MenuCounts {
        if load {
            if let (Some(slug), Some(token)) = (&info.slug, &info.token) {
                let rh = self.repos.entry(info.path.clone()).or_default();
                if !rh.closed {
                    if rh.pulls.stale() {
                        rh.pulls.loading = true;
                        let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
                        spawn(&self.tx, &self.ctx, move || Msg::Pulls {
                            result: github::list_pulls(&token, &slug, "open").map_err(err),
                            repo,
                            closed: false,
                        });
                    }
                    if rh.issues.stale() {
                        rh.issues.loading = true;
                        let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
                        spawn(&self.tx, &self.ctx, move || Msg::Issues {
                            result: github::list_issues(&token, &slug, "open").map_err(err),
                            repo,
                            closed: false,
                        });
                    }
                }
            }
        }
        let rh = self.repos.get(&info.path);
        let open = rh.filter(|r| !r.closed);
        MenuCounts {
            prs: open.and_then(|r| r.pulls.value.as_ref()).map(Vec::len),
            issues: open.and_then(|r| r.issues.value.as_ref()).map(Vec::len),
            running: self.actions.running(&info.path),
            release: self.releases.latest(&info.path),
        }
    }

    /// The list GitHub mode shows for a repository.
    pub fn section(&self, repo: &std::path::Path) -> Section {
        let kind = self.repos.get(repo).map(|r| r.kind).unwrap_or_default();
        match kind {
            ListKind::Pulls => Section::Pulls,
            ListKind::Issues => Section::Issues,
            ListKind::Actions if self.actions.this_branch(repo) => Section::Ci,
            ListKind::Actions => Section::Actions,
            ListKind::Releases => Section::Releases,
        }
    }

    /// Show this list in GitHub mode (the project menu's items).
    pub fn show_section(&mut self, repo: &std::path::Path, s: Section) {
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        let kind = match s {
            Section::Pulls => ListKind::Pulls,
            Section::Issues => ListKind::Issues,
            Section::Actions | Section::Ci => ListKind::Actions,
            Section::Releases => ListKind::Releases,
        };
        if rh.kind != kind {
            rh.kind = kind;
            rh.selected = None;
        }
        match s {
            Section::Actions => self.actions.set_this_branch(repo, false),
            Section::Ci => self.actions.set_this_branch(repo, true),
            _ => {}
        }
    }

    /// The repository whose pull request was just created (to show it).
    pub fn take_created(&mut self) -> Option<PathBuf> {
        self.created.take()
    }

    /// Pull requests created since the last call: (repository, head branch, URL).
    pub fn take_opened_prs(&mut self) -> Vec<(PathBuf, String, String)> {
        std::mem::take(&mut self.opened_prs)
    }

    fn load_list(&mut self, info: &RepoInfo) {
        let (Some(slug), Some(token)) = (&info.slug, &info.token) else {
            return;
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        if !rh.asked_default {
            rh.asked_default = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                if let Ok(name) = github::default_branch(&token, &slug) {
                    let _ = tx.send(Msg::DefaultBranch { repo, name });
                    ctx.request_repaint();
                }
            });
        }
        let closed = rh.closed;
        let state = if closed { "closed" } else { "open" };
        let repo = info.path.clone();
        match rh.kind {
            ListKind::Pulls if rh.pulls.stale() => {
                rh.pulls.loading = true;
                let (slug, token) = (slug.clone(), token.clone());
                spawn(&self.tx, &self.ctx, move || Msg::Pulls {
                    result: github::list_pulls(&token, &slug, state).map_err(err),
                    repo,
                    closed,
                });
            }
            ListKind::Issues if rh.issues.stale() => {
                rh.issues.loading = true;
                let (slug, token) = (slug.clone(), token.clone());
                spawn(&self.tx, &self.ctx, move || Msg::Issues {
                    result: github::list_issues(&token, &slug, state).map_err(err),
                    repo,
                    closed,
                });
            }
            _ => {}
        }
    }

    fn load_detail(&mut self, info: &RepoInfo, n: u64) {
        let (Some(slug), Some(token)) = (&info.slug, &info.token) else {
            return;
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        let is_pr = rh.kind == ListKind::Pulls;
        let d = rh.details.entry(n).or_default();
        if d.loading || d.loaded {
            return;
        }
        d.loading = true;
        let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
        let (remote, default) = (info.remote.clone(), rh.default_branch.clone());
        spawn(&self.tx, &self.ctx, move || {
            let result = (|| -> Result<DetailData, github::ApiError> {
                if is_pr {
                    let pull = github::get_pull(&token, &slug, n)?;
                    let files = github::pull_files(&token, &slug, n).ok();
                    let comments = github::issue_comments(&token, &slug, n).unwrap_or_default();
                    let reviews = github::pull_reviews(&token, &slug, n).unwrap_or_default();
                    let checks = github::checks(&token, &slug, &pull.head.sha).ok();
                    let threads = github::review_threads(&token, &slug, n).ok();
                    let below = stack::merged_below(
                        &token,
                        &slug,
                        &repo,
                        remote.as_deref(),
                        default.as_deref(),
                        &pull,
                    );
                    Ok(DetailData {
                        pull: Some(pull),
                        issue: None,
                        files,
                        comments,
                        reviews,
                        checks,
                        threads,
                        below,
                    })
                } else {
                    let issue = github::get_issue(&token, &slug, n)?;
                    let comments = github::issue_comments(&token, &slug, n).unwrap_or_default();
                    Ok(DetailData {
                        pull: None,
                        issue: Some(issue),
                        files: None,
                        comments,
                        reviews: Vec::new(),
                        checks: None,
                        threads: None,
                        below: None,
                    })
                }
            })();
            Msg::Detail {
                repo,
                n,
                result: result.map(Box::new).map_err(err),
            }
        });
    }

    /// Run a write call (merge, review, comment, close …) in the background.
    fn act(
        &mut self,
        info: &RepoInfo,
        n: u64,
        label: &str,
        done: String,
        f: impl FnOnce(&str, &str) -> Result<(), github::ApiError> + Send + 'static,
    ) {
        let (Some(slug), Some(token)) = (info.slug.clone(), info.token.clone()) else {
            return;
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        rh.busy = Some(label.to_string());
        let repo = info.path.clone();
        spawn(&self.tx, &self.ctx, move || Msg::Done {
            repo,
            n: Some(n),
            result: f(&token, &slug).map(|_| done).map_err(err),
        });
    }

    /// Create the pull request right away (the branch is already on the remote).
    pub fn create_now(&mut self, pr: NewPr) {
        self.create = None;
        let repo = pr.repo.clone();
        spawn(&self.tx, &self.ctx, move || {
            let result = github::create_pull(
                &pr.token, &pr.slug, &pr.title, &pr.body, &pr.head, &pr.base, pr.draft,
            );
            // then what the form's sidebar asked for
            let mut problems = Vec::new();
            if let Ok(created) = &result {
                let n = created.number;
                if !pr.assignees.is_empty() || !pr.labels.is_empty() || pr.milestone.is_some() {
                    if let Err(e) = github::set_issue_meta(
                        &pr.token,
                        &pr.slug,
                        n,
                        &pr.assignees,
                        &pr.labels,
                        pr.milestone,
                    ) {
                        problems.push(format!("assignees / labels / milestone failed: {e}"));
                    }
                }
                if !pr.reviewers.is_empty() {
                    if let Err(e) = github::request_reviewers(&pr.token, &pr.slug, n, &pr.reviewers)
                    {
                        problems.push(format!("asking for reviews failed: {e}"));
                    }
                }
            }
            Msg::Created {
                repo,
                result: result.map(Box::new).map_err(err),
                warning: (!problems.is_empty()).then(|| problems.join("; ")),
            }
        });
    }

    // ------------------------------------------------------------------ new pull request

    /// Open the "New pull request" form for `head` (e.g. the current branch or an agent's branch).
    #[allow(clippy::too_many_arguments)]
    pub fn open_create(
        &mut self,
        info: &RepoInfo,
        head: &str,
        needs_push: bool,
        commit: Option<(PathBuf, String)>,
        title: &str,
        body: &str,
        base: Option<&str>,
    ) -> Result<(), String> {
        let slug = info
            .slug
            .clone()
            .ok_or("This repository has no GitHub remote")?;
        let token = info
            .token
            .clone()
            .ok_or("Connect a GitHub account first (Sign in, top right)")?;
        let remote = info.remote.clone().ok_or("This repository has no remote")?;
        let mut remote_branches: Vec<String> = info
            .remote_branches
            .iter()
            .filter_map(|b| b.strip_prefix(&format!("{remote}/")).map(String::from))
            .filter(|b| b != "HEAD")
            .collect();
        remote_branches.sort();
        remote_branches.dedup();
        let templates = crate::prform::templates(&info.path);
        let prefill = commit.is_none();
        let heads = if commit.is_none() {
            head_options(head, needs_push, &remote_branches, &info.locals)
        } else {
            Vec::new()
        };
        let known = self
            .repos
            .get(&info.path)
            .and_then(|r| r.default_branch.clone());
        // built on another open pull request's branch → stack on it
        let stacked = if base.is_none() && commit.is_none() {
            self.repos
                .get(&info.path)
                .and_then(|r| r.pulls.value.as_ref())
                .and_then(|pulls| stack::stack_parent(&info.path, &remote, &slug, head, pulls))
        } else {
            None
        };
        let team_base = info
            .team_base
            .as_deref()
            .filter(|b| *b != head && remote_branches.iter().any(|x| x == b));
        let base = base
            .or(stacked.as_ref().map(|(_, b)| b.as_str()))
            .or(team_base);
        let base_auto = base.is_none() && known.is_none();
        let base = pick_base(base, known.as_deref(), &remote_branches, head);
        self.create = Some(CreateForm {
            repo: info.path.clone(),
            slug,
            token,
            remote,
            head: head.to_string(),
            needs_push,
            commit,
            title: title.to_string(),
            body: body.to_string(),
            base,
            remote_branches,
            heads,
            head_filter: String::new(),
            base_filter: String::new(),
            stacked,
            title_auto: true,
            focus: true,
            base_auto,
            default_branch: known,
            login: info.login.clone(),
            preview: false,
            reviewers: info.team_reviewers.clone(),
            assignees: Vec::new(),
            labels: info.team_labels.clone(),
            milestone: None,
            pick_filter: String::new(),
            prefill: prefill && body.is_empty(),
            body_auto: true,
            template: (!templates.is_empty()).then_some(0),
            templates,
            compare: None,
            show_commits: false,
            show_files: false,
            claude: crate::agents::AgentKind::Claude.find(),
            ai: None,
            ai_error: None,
        });
        // people / labels / milestones / issues for the sidebar
        let rh = self.repos.entry(info.path.clone()).or_default();
        if rh.meta.stale() || rh.meta.error.is_some() {
            rh.meta = Loadable {
                loading: true,
                ..Default::default()
            };
            let (slug, token, repo) = (
                info.slug.clone().unwrap_or_default(),
                info.token.clone().unwrap_or_default(),
                info.path.clone(),
            );
            spawn(&self.tx, &self.ctx, move || Msg::Meta {
                repo,
                result: github::pr_meta(&token, &slug).map_err(err),
            });
        }
        if base_auto {
            // ask for the real default branch; `poll` swaps it in
            let rh = self.repos.entry(info.path.clone()).or_default();
            rh.asked_default = false;
            self.load_list(info);
        }
        Ok(())
    }

    /// "New pull request" for the current branch (pushing it first when needed).
    pub fn open_create_for_branch(&mut self, info: &RepoInfo) -> Result<(), String> {
        let b = info.branch.clone().ok_or("Check out a branch first")?;
        let needs_push = !info.has_upstream || info.ahead > 0;
        self.open_create(info, &b, needs_push, None, &title_from_branch(&b), "", None)
    }

    pub fn create_dialog(&mut self, ctx: &egui::Context) -> Vec<HubAction> {
        let mut out = Vec::new();
        let Some(f) = &mut self.create else {
            return out;
        };
        let mut close = false;
        let mut submit: Option<bool> = None; // Some(draft)
        let rh = self.repos.entry(f.repo.clone()).or_default();
        // an open pull request from the picked branch already?
        let existing: Option<u64> = rh.pulls.value.as_ref().and_then(|v| {
            v.iter()
                .find(|p| p.state == "open" && p.head.ref_name == f.head)
                .map(|p| p.number)
        });
        let meta = rh.meta.value.clone();
        let meta_loading = rh.meta.loading;
        if let Some(rx) = &f.ai {
            match rx.try_recv() {
                Ok(Ok((title, body))) => {
                    f.title = title;
                    f.body = body;
                    f.title_auto = false;
                    f.body_auto = false;
                    f.preview = true;
                    f.ai = None;
                }
                Ok(Err(e)) => {
                    f.ai_error = Some(e);
                    f.ai = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => f.ai = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(250))
                }
            }
        }

        // commits / files / merge check for the picked branches (recomputed when they change)
        if f.compare
            .as_ref()
            .is_none_or(|(h, b, _)| *h != f.head || *b != f.base)
        {
            let base = vec![format!("{}/{}", f.remote, f.base), f.base.clone()];
            let head = vec![f.head.clone(), format!("{}/{}", f.remote, f.head)];
            let c = crate::prform::compare(&f.repo, &base, &head);
            if f.prefill {
                if let Ok(c) = &c {
                    let tpl = f
                        .template
                        .and_then(|i| f.templates.get(i))
                        .map(|t| t.1.as_str());
                    let (title, body) = crate::prform::suggest(c, &title_from_branch(&f.head), tpl);
                    if f.title_auto {
                        f.title = title;
                    }
                    if f.body_auto {
                        f.body = body;
                    }
                }
            }
            f.compare = Some((f.head.clone(), f.base.clone(), c));
        }

        let screen = ctx.content_rect();
        // Esc with a branch list open closes only the list, not the form
        let list_open = egui::Popup::is_any_open(ctx);
        egui::Modal::new(egui::Id::unique("hub_new_pr")).show(ctx, |ui| {
            let width = (screen.width() - 80.0).clamp(560.0, 1000.0);
            ui.set_width(width);
            let p = pal(ui);
            // ---- header
            ui.horizontal(|ui| {
                ui.label(RichText::new(egui::special_emojis::GITHUB.to_string()).size(22.0).color(p.text_strong));
                ui.label(RichText::new("Open a pull request").size(18.0).strong().color(p.text_strong));
                ui.label(RichText::new(format!("{} · {}", f.slug, f.remote)).color(p.faint));
            });
            ui.add_space(8.0);
            // ---- branches: base ← head, like GitHub
            let mut head_changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("base:").color(p.subtext));
                // a click in the filter must not close the list (a ComboBox closes on any click)
                egui::ComboBox::from_id_salt("new_pr_base")
                    .selected_text(RichText::new(f.base.as_str()).monospace())
                    .width(240.0)
                    .height(360.0)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        let enter = filter_field(ui, &mut f.base_filter);
                        let q = f.base_filter.trim().to_lowercase();
                        let mut pick = None;
                        for b in f.remote_branches.iter().filter(|b| **b != f.head && (q.is_empty() || b.to_lowercase().contains(&q))) {
                            let label = if f.default_branch.as_deref() == Some(b.as_str()) { format!("{b}   (default)") } else { b.clone() };
                            if ui.selectable_label(f.base == *b, label).clicked() || (enter && pick.is_none()) {
                                pick = Some(b.clone());
                            }
                        }
                        if let Some(b) = pick {
                            f.base = b;
                            f.base_auto = false;
                            f.base_filter.clear();
                            ui.close();
                        }
                    });
                if let Some((k, _)) = f.stacked.as_ref().filter(|(_, b)| *b == f.base) {
                    ui.label(RichText::new(format!("stacked on #{k}")).small().color(p.accent_hover))
                        .on_hover_text("This branch was built on that pull request's branch — merge it first; FoxLayers can restack this one after");
                }
                ui.label(RichText::new("←").size(16.0).color(p.faint));
                ui.label(RichText::new("compare:").color(p.subtext));
                if f.heads.is_empty() {
                    ui.label(RichText::new(&f.head).monospace().color(p.accent_hover));
                } else {
                    let cur = f.heads.iter().find(|h| h.name == f.head).cloned();
                    let shown = match &cur {
                        Some(h) if h.push && !h.on_remote => format!("{}  (local — pushed first)", h.name),
                        Some(h) if h.push => format!("{}  (↑ pushed first)", h.name),
                        _ => f.head.clone(),
                    };
                    egui::ComboBox::from_id_salt("new_pr_head")
                        .selected_text(RichText::new(shown).monospace())
                        .width(300.0)
                        .height(360.0)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show_ui(ui, |ui| {
                            let enter = filter_field(ui, &mut f.head_filter);
                            let q = f.head_filter.trim().to_lowercase();
                            let mut section = "";
                            let mut pick = None;
                            for (i, h) in f.heads.iter().enumerate().filter(|(_, h)| q.is_empty() || h.name.to_lowercase().contains(&q)) {
                                let sec = if i == 0 { "CURRENT BRANCH" } else if h.on_remote { "ON THE REMOTE" } else { "LOCAL ONLY — PUSHED FIRST" };
                                if sec != section {
                                    section = sec;
                                    ui.label(RichText::new(sec).small().color(p.faint));
                                }
                                let label = if h.push && h.on_remote { format!("{}   ↑ local commits, pushed first", h.name) } else { h.name.clone() };
                                if ui.selectable_label(f.head == h.name, label).clicked() || (enter && pick.is_none()) {
                                    pick = Some(h.name.clone());
                                }
                            }
                            if let Some(h) = pick {
                                if f.head != h {
                                    f.head = h;
                                    head_changed = true;
                                }
                                f.head_filter.clear();
                                ui.close();
                            }
                        });
                }
                // merge check
                match f.compare.as_ref().map(|c| &c.2) {
                    Some(Ok(c)) if c.commits.is_empty() => {
                        ui.label(RichText::new("· nothing to compare — the branches are identical").color(p.yellow));
                    }
                    Some(Ok(c)) => match c.mergeable {
                        Some(true) => {
                            ui.label(RichText::new("✔ Able to merge").strong().color(p.green))
                                .on_hover_text("These branches can be automatically merged.");
                        }
                        Some(false) => {
                            ui.label(RichText::new("× Can't automatically merge").strong().color(p.red))
                                .on_hover_text("You can still open it and resolve the conflicts.");
                        }
                        None => {}
                    },
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("· {e}")).small().color(p.faint));
                    }
                    None => {}
                }
            });
            if head_changed {
                if let Some(h) = f.heads.iter().find(|h| h.name == f.head) {
                    f.needs_push = h.push;
                }
                if f.base == f.head {
                    f.base = pick_base(None, f.default_branch.as_deref(), &f.remote_branches, &f.head);
                }
                if f.title_auto && !f.prefill {
                    f.title = title_from_branch(&f.head);
                }
            }
            if let Some(n) = existing {
                ui.label(RichText::new(format!("#{n} is already open from {} — creating another one is possible but usually not what you want.", f.head)).color(p.yellow));
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .id_salt("new_pr_body")
                .max_height((screen.height() - 230.0).max(260.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {

            // ---- two columns: title + description | reviewers, assignees, labels, milestone
            let side_w = 250.0;
            let main_w = (ui.available_width() - side_w - 24.0).max(320.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(main_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(main_w);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut f.title)
                            .hint_text("Title")
                            .font(egui::FontId::proportional(15.0))
                            .desired_width(f32::INFINITY)
                            .margin(vec2(10.0, 7.0)),
                    );
                    if r.changed() {
                        f.title_auto = false;
                    }
                    if f.focus {
                        r.request_focus();
                        f.focus = false;
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let mut idx = usize::from(f.preview);
                        if theme::segmented(ui, &["Write", "Preview"], &mut idx) {
                            f.preview = idx == 1;
                        }
                        if f.ai.is_some() {
                            ui.add(egui::Spinner::new().size(14.0));
                            ui.label(RichText::new("Claude is writing…").color(p.accent_hover));
                        } else {
                            let r = ui
                                .add_enabled(f.claude.is_some(), egui::Button::new("✨ Suggest"))
                                .on_hover_text("Claude Code writes the title and description from the commits and the diff (fills in the template)")
                                .on_disabled_hover_text("Install Claude Code (the `claude` command) to use this");
                            if r.clicked() {
                                if let Some(exe) = f.claude.clone() {
                                    let (tx, rx) = channel();
                                    let dir = f.repo.clone();
                                    let base = vec![format!("{}/{}", f.remote, f.base), f.base.clone()];
                                    let head = vec![f.head.clone(), format!("{}/{}", f.remote, f.head)];
                                    let tpl = f.template.and_then(|i| f.templates.get(i)).map(|t| t.1.clone());
                                    let ctx2 = ui.ctx().clone();
                                    std::thread::spawn(move || {
                                        let _ = tx.send(crate::aicommit::write_pr(&exe, &dir, &base, &head, tpl.as_deref()));
                                        ctx2.request_repaint();
                                    });
                                    f.ai = Some(rx);
                                    f.ai_error = None;
                                }
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // link an issue: "Closes #n"
                            let link = ui.button("Link issue").on_hover_text("Add “Closes #n” — merging closes the issue");
                            egui::Popup::menu(&link).show(|ui| {
                                ui.set_min_width(320.0);
                                ui.add(egui::TextEdit::singleline(&mut f.pick_filter).hint_text("🔍  Filter issues").desired_width(f32::INFINITY));
                                match &meta {
                                    None => {
                                        ui.label(RichText::new(if meta_loading { "Loading…" } else { "Couldn't load issues" }).weak());
                                    }
                                    Some(m) if m.issues.is_empty() => {
                                        ui.label(RichText::new("No open issues").weak());
                                    }
                                    Some(m) => {
                                        let q = f.pick_filter.trim().to_lowercase();
                                        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                                            for (n, title) in m.issues.iter().filter(|(n, t)| q.is_empty() || t.to_lowercase().contains(&q) || n.to_string() == q) {
                                                if ui.button(format!("#{n}  {title}")).clicked() {
                                                    if !f.body.is_empty() && !f.body.ends_with('\n') {
                                                        f.body.push('\n');
                                                    }
                                                    f.body.push_str(&format!("\nCloses #{n}\n"));
                                                    f.body_auto = false;
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                }
                            });
                            if !f.templates.is_empty() {
                                let name = f.template.and_then(|i| f.templates.get(i)).map(|t| t.0.clone()).unwrap_or_else(|| "None".into());
                                egui::ComboBox::from_id_salt("new_pr_template")
                                    .selected_text(format!("Template: {name}"))
                                    .width(170.0)
                                    .show_ui(ui, |ui| {
                                        let mut pick = None;
                                        if ui.selectable_label(f.template.is_none(), "None").clicked() {
                                            pick = Some(None);
                                        }
                                        for (i, (n, _)) in f.templates.iter().enumerate() {
                                            if ui.selectable_label(f.template == Some(i), n).clicked() {
                                                pick = Some(Some(i));
                                            }
                                        }
                                        if let Some(t) = pick {
                                            f.template = t;
                                            f.body = t.and_then(|i| f.templates.get(i)).map(|x| x.1.clone()).unwrap_or_default();
                                            f.body_auto = false;
                                        }
                                    });
                            }
                        });
                    });
                    if let Some(e) = &f.ai_error {
                        ui.label(RichText::new(format!("✨ {e}")).small().color(p.red));
                    }
                    ui.add_space(4.0);
                    if f.preview {
                        egui::Frame::new()
                            .fill(p.input)
                            .stroke(egui::Stroke::new(1.0, p.border))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(240.0);
                                if f.body.trim().is_empty() {
                                    ui.label(RichText::new("Nothing to preview").weak());
                                } else {
                                    egui::ScrollArea::vertical().id_salt("new_pr_preview").max_height(360.0).show(ui, |ui| {
                                        crate::markdown::show(ui, &f.body);
                                    });
                                }
                            });
                    } else {
                        let r = ui.add(
                            egui::TextEdit::multiline(&mut f.body)
                                .hint_text("Add a description (Markdown)")
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(13)
                                .desired_width(f32::INFINITY)
                                .margin(vec2(10.0, 8.0)),
                        );
                        if r.changed() {
                            f.body_auto = false;
                        }
                    }
                });
                ui.add_space(12.0);
                ui.allocate_ui_with_layout(vec2(side_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(side_w);
                    let people = meta.as_ref().map(|m| m.people.clone()).unwrap_or_default();
                    let state = if meta_loading { "Loading…" } else if meta.is_none() { "Couldn't load" } else { "" };
                    side_picker(ui, "Reviewers", "No reviews requested", &mut f.reviewers, &people, &mut f.pick_filter, state, None, None);
                    side_picker(ui, "Assignees", "No one", &mut f.assignees, &people, &mut f.pick_filter, state, None, f.login.as_deref());
                    let labels: Vec<String> = meta.as_ref().map(|m| m.labels.iter().map(|l| l.name.clone()).collect()).unwrap_or_default();
                    let colors: Vec<(String, Color32)> = meta
                        .as_ref()
                        .map(|m| m.labels.iter().map(|l| (l.name.clone(), hex_color(&l.color))).collect())
                        .unwrap_or_default();
                    side_picker(ui, "Labels", "None yet", &mut f.labels, &labels, &mut f.pick_filter, state, Some(&colors), None);
                    // milestone: one of
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Milestone").strong().color(p.subtext));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let r = ui.small_button("⚙");
                            egui::Popup::menu(&r).show(|ui| {
                                ui.set_min_width(220.0);
                                if ui.selectable_label(f.milestone.is_none(), "No milestone").clicked() {
                                    f.milestone = None;
                                }
                                for (n, t) in meta.as_ref().map(|m| m.milestones.clone()).unwrap_or_default() {
                                    if ui.selectable_label(f.milestone == Some(n), t).clicked() {
                                        f.milestone = Some(n);
                                    }
                                }
                            });
                        });
                    });
                    let ms = f.milestone.and_then(|n| meta.as_ref()?.milestones.iter().find(|m| m.0 == n).map(|m| m.1.clone()));
                    ui.label(RichText::new(ms.unwrap_or_else(|| "No milestone".into())).small().color(p.faint));
                    ui.separator();
                });
            });

            // ---- commits and files, like the bottom of GitHub's compare page
            if let Some((_, _, Ok(c))) = &f.compare {
                ui.add_space(10.0);
                ui.separator();
                let (a, d) = c.files.iter().fold((0, 0), |(a, d), x| (a + x.added, d + x.removed));
                ui.horizontal(|ui| {
                    if ui.selectable_label(f.show_commits, format!("⎇ {} commit(s)", c.commits.len())).clicked() {
                        f.show_commits = !f.show_commits;
                    }
                    if ui.selectable_label(f.show_files, format!("{} file(s) changed", c.files.len())).clicked() {
                        f.show_files = !f.show_files;
                    }
                    ui.label(RichText::new(format!("+{a}")).monospace().color(p.green));
                    ui.label(RichText::new(format!("−{d}")).monospace().color(p.red));
                    let authors: std::collections::BTreeSet<&str> = c.commits.iter().map(|x| x.author.as_str()).collect();
                    ui.label(RichText::new(format!("· {} contributor(s)", authors.len())).color(p.faint));
                });
                if f.show_commits {
                    egui::ScrollArea::vertical().id_salt("new_pr_commits").max_height(200.0).show(ui, |ui| {
                        for cm in &c.commits {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&cm.short).monospace().color(p.faint));
                                ui.add(egui::Label::new(RichText::new(&cm.subject).color(p.text)).truncate());
                                ui.label(RichText::new(&cm.author).small().color(p.faint));
                            });
                        }
                    });
                }
                if f.show_files {
                    egui::ScrollArea::vertical().id_salt("new_pr_files").max_height(220.0).show(ui, |ui| {
                        for fl in &c.files {
                            ui.horizontal(|ui| {
                                let col = match fl.status {
                                    'A' => p.green,
                                    'D' => p.red,
                                    'R' => p.blue,
                                    _ => p.yellow,
                                };
                                ui.label(RichText::new(fl.status.to_string()).monospace().color(col));
                                ui.add(egui::Label::new(RichText::new(&fl.path).monospace().color(p.text)).truncate());
                                ui.label(RichText::new(format!("+{} −{}", fl.added, fl.removed)).monospace().small().color(p.faint));
                            });
                        }
                    });
                }
            }
                });
            // ---- create (always visible below the scrolling part)
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                let ok = !f.title.trim().is_empty() && !f.base.is_empty() && f.base != f.head;
                let label = if f.needs_push { "Push & create pull request" } else { "Create pull request" };
                if theme::primary_button(ui, label, ok).clicked() {
                    submit = Some(false);
                }
                let more = ui.add_enabled(ok, egui::Button::new("▾").min_size(vec2(0.0, 28.0)));
                egui::Popup::menu(&more).show(|ui| {
                    if ui.button("Create draft pull request").on_hover_text("Can't be merged until it's marked ready for review").clicked() {
                        submit = Some(true);
                        ui.close();
                    }
                });
                if ui.add(egui::Button::new("Cancel").min_size(vec2(0.0, 28.0))).clicked() || (!list_open && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
                    close = true;
                }
                if f.needs_push {
                    ui.label(
                        RichText::new(format!(
                            "{} will be {}pushed to {} first.",
                            f.head,
                            if f.commit.is_some() { "committed and " } else { "" },
                            f.remote
                        ))
                        .small()
                        .color(p.faint),
                    );
                }
            });

        });
        if let Some(draft) = submit {
            let f = self.create.take().unwrap();
            let pr = NewPr {
                repo: f.repo,
                slug: f.slug,
                token: f.token,
                title: f.title.trim().to_string(),
                body: f.body,
                head: f.head.clone(),
                base: f.base,
                draft,
                reviewers: f.reviewers,
                assignees: f.assignees,
                labels: f.labels,
                milestone: f.milestone,
            };
            if f.needs_push {
                out.push(HubAction::PushThenCreate {
                    remote: f.remote,
                    branch: f.head,
                    commit: f.commit,
                    pr: Box::new(pr),
                });
            } else {
                self.create_now(pr);
            }
        } else if close {
            self.create = None;
        }
        out
    }

    // ------------------------------------------------------------------ page header

    /// The page's header (the FoxTrace look): GitHub · owner/repo, the list's name, how many,
    /// and the list's main actions (New pull request / View #n, reload).
    pub fn page_header(&mut self, ui: &mut egui::Ui, info: &RepoInfo) -> Vec<HubAction> {
        use crate::look::{self, Kind};
        let mut out = Vec::new();
        let overline = match &info.slug {
            Some(s) => format!("GitHub · {s}"),
            None => "GitHub".to_string(),
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        let kind = rh.kind;
        let title = match kind {
            ListKind::Pulls => "Pull requests",
            ListKind::Issues => "Issues",
            ListKind::Actions => "Actions",
            ListKind::Releases => "Releases",
        };
        let state = if rh.closed { "closed" } else { "open" };
        let count = |n: Option<usize>, one: &str| match n {
            None => "Reading from GitHub…".to_string(),
            Some(0) => format!("No {state} {one}s"),
            Some(1) => format!("1 {state} {one}"),
            Some(n) => format!("{n} {state} {one}s"),
        };
        let lead = if info.slug.is_none() {
            "This project has no GitHub remote yet".to_string()
        } else if info.token.is_none() {
            "Connect a GitHub account to see pull requests, issues and CI".to_string()
        } else {
            match kind {
                ListKind::Pulls => count(rh.pulls.value.as_ref().map(Vec::len), "pull request"),
                ListKind::Issues => count(rh.issues.value.as_ref().map(Vec::len), "issue"),
                ListKind::Actions => "Workflow runs — pick one for its jobs and logs".to_string(),
                ListKind::Releases => "Published releases and drafts".to_string(),
            }
        };
        let loading = match kind {
            ListKind::Pulls => rh.pulls.loading,
            ListKind::Issues => rh.issues.loading,
            _ => false,
        };
        let existing = match (kind, info.branch.as_deref()) {
            (ListKind::Pulls, Some(b)) => pr_for_branch(rh, b),
            _ => None,
        };
        let (mut create, mut view, mut reload) = (false, None, false);
        ui.add_space(14.0);
        look::page_header(ui, &overline, title, &lead, |ui| {
            if info.slug.is_none() {
                if look::button(ui, "plus", "Add remote…", Kind::Primary, false, true).clicked() {
                    out.push(HubAction::AddRemote);
                }
                return;
            }
            if info.token.is_none() {
                if look::button(ui, "gh", "Connect GitHub", Kind::Primary, false, true).clicked() {
                    out.push(HubAction::SignIn);
                }
                return;
            }
            if kind == ListKind::Pulls {
                match existing {
                    Some(n) => {
                        if look::button(ui, "pr", &format!("View #{n}"), Kind::Primary, false, true)
                            .on_hover_text("The current branch already has an open pull request")
                            .clicked()
                        {
                            view = Some(n);
                        }
                    }
                    None => {
                        if look::button(
                            ui,
                            "plus",
                            "New pull request",
                            Kind::Primary,
                            false,
                            info.branch.is_some(),
                        )
                        .on_hover_text("Open a pull request for the current branch")
                        .clicked()
                        {
                            create = true;
                        }
                    }
                }
            }
            if matches!(kind, ListKind::Pulls | ListKind::Issues) {
                if loading {
                    ui.add(egui::Spinner::new().size(16.0));
                } else if look::button(ui, "refresh", "", Kind::Secondary, false, true)
                    .on_hover_text("Reload from GitHub")
                    .clicked()
                {
                    reload = true;
                }
            }
        });
        ui.add_space(14.0);
        let rh = self.repos.entry(info.path.clone()).or_default();
        if let Some(n) = view {
            rh.selected = Some(n);
            rh.tab = DetailTab::Conversation;
        }
        if reload {
            rh.pulls.at = None;
            rh.pulls.error = None;
            rh.issues.at = None;
            rh.issues.error = None;
            rh.details.clear();
        }
        if create {
            if let Err(e) = self.open_create_for_branch(info) {
                out.push(HubAction::Notify(e, false));
            }
        }
        out
    }

    // ------------------------------------------------------------------ sidebar

    pub fn sidebar(&mut self, ui: &mut egui::Ui, info: &RepoInfo) -> Vec<HubAction> {
        let out = Vec::new();
        let p = pal(ui);
        if info.slug.is_some() && info.token.is_some() {
            self.load_list(info);
        }
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(320.0)
            .size_range(220.0..=520.0)
            .frame(theme::panel(p.base, 20, 6))
            .show(ui, |ui| {
                // the page header names the repository and the list (`page_header`)
                if info.slug.is_none() || info.token.is_none() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(if info.slug.is_none() {
                            "Add a GitHub remote (the button above) to see its pull requests, issues and CI."
                        } else {
                            "Connect a GitHub account (the button above) to see pull requests and issues."
                        })
                        .color(p.subtext),
                    );
                    return;
                }
                let rh = self.repos.entry(info.path.clone()).or_default();
                ui.add_space(4.0);
                if rh.kind == ListKind::Actions {
                    ui.add_space(6.0);
                    self.actions.sidebar(ui, info);
                    return;
                }
                if rh.kind == ListKind::Releases {
                    let default = rh.default_branch.clone();
                    ui.add_space(6.0);
                    self.releases.sidebar(ui, info, default.as_deref());
                    return;
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let mut sel = usize::from(rh.closed);
                    ui.push_id("gh_state", |ui| {
                        theme::segmented(ui, &["Open", "Closed"], &mut sel);
                    });
                    let closed = sel == 1;
                    if closed != rh.closed {
                        rh.closed = closed;
                        rh.pulls = Loadable::default();
                        rh.issues = Loadable::default();
                    }
                });
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::singleline(&mut rh.filter)
                        .hint_text("Filter")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                let rh = self.repos.entry(info.path.clone()).or_default();
                let q = rh.filter.trim().to_lowercase();
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        match rh.kind {
                            ListKind::Pulls => {
                                if let Some(e) = &rh.pulls.error {
                                    ui.label(RichText::new(e).color(p.red));
                                }
                                let list = rh.pulls.value.clone().unwrap_or_default();
                                if rh.pulls.value.is_some() && list.is_empty() {
                                    ui.label(
                                        RichText::new(if rh.closed {
                                            "No closed pull requests."
                                        } else {
                                            "No open pull requests."
                                        })
                                        .color(p.faint),
                                    );
                                }
                                // stacked pull requests under their parent
                                let rows: Vec<(usize, usize)> = if q.is_empty() {
                                    stack::order(&list)
                                } else {
                                    (0..list.len()).map(|i| (i, 0)).collect()
                                };
                                for (pr, depth) in rows
                                    .into_iter()
                                    .map(|(i, d)| (&list[i], d))
                                    .filter(|(x, _)| {
                                        q.is_empty()
                                            || x.title.to_lowercase().contains(&q)
                                            || x.number.to_string() == q
                                    })
                                {
                                    let (icon, color) = pr_icon(pr, p);
                                    let sub = format!(
                                        "{} · {} → {} · {}",
                                        pr.user.login,
                                        pr.head.ref_name,
                                        pr.base.ref_name,
                                        ago(&pr.updated_at)
                                    );
                                    let title = if depth == 0 {
                                        format!("#{}  {}", pr.number, pr.title)
                                    } else {
                                        format!(
                                            "{}↳ #{}  {}",
                                            "   ".repeat(depth - 1),
                                            pr.number,
                                            pr.title
                                        )
                                    };
                                    if list_row(
                                        ui,
                                        icon,
                                        color,
                                        &title,
                                        &sub,
                                        rh.selected == Some(pr.number),
                                    )
                                    .clicked()
                                    {
                                        rh.selected = Some(pr.number);
                                        rh.tab = DetailTab::Conversation;
                                    }
                                }
                            }
                            ListKind::Actions | ListKind::Releases => {}
                            ListKind::Issues => {
                                if let Some(e) = &rh.issues.error {
                                    ui.label(RichText::new(e).color(p.red));
                                }
                                let list = rh.issues.value.clone().unwrap_or_default();
                                if rh.issues.value.is_some() && list.is_empty() {
                                    ui.label(
                                        RichText::new(if rh.closed {
                                            "No closed issues."
                                        } else {
                                            "No open issues."
                                        })
                                        .color(p.faint),
                                    );
                                }
                                for is in list.iter().filter(|x| {
                                    q.is_empty()
                                        || x.title.to_lowercase().contains(&q)
                                        || x.number.to_string() == q
                                }) {
                                    let (icon, color) = if is.state == "open" {
                                        ("●", p.green)
                                    } else {
                                        ("✔", p.purple)
                                    };
                                    let mut sub =
                                        format!("{} · {}", is.user.login, ago(&is.updated_at));
                                    if is.comments > 0 {
                                        sub.push_str(&format!(" · 💬 {}", is.comments));
                                    }
                                    if list_row(
                                        ui,
                                        icon,
                                        color,
                                        &format!("#{}  {}", is.number, is.title),
                                        &sub,
                                        rh.selected == Some(is.number),
                                    )
                                    .clicked()
                                    {
                                        rh.selected = Some(is.number);
                                    }
                                }
                            }
                        }
                    });
            });
        out
    }

    // ------------------------------------------------------------------ main area

    pub fn main(&mut self, ui: &mut egui::Ui, info: &RepoInfo) -> Vec<HubAction> {
        if self
            .repos
            .get(&info.path)
            .is_some_and(|r| r.kind == ListKind::Actions)
            && info.slug.is_some()
            && info.token.is_some()
        {
            return self.actions.main(ui, info);
        }
        if let Some(rh) = self
            .repos
            .get(&info.path)
            .filter(|r| r.kind == ListKind::Releases)
        {
            if info.slug.is_some() && info.token.is_some() {
                let default = rh.default_branch.clone();
                return self.releases.main(ui, info, default.as_deref());
            }
        }
        let mut out = Vec::new();
        let selected = self.repos.get(&info.path).and_then(|r| r.selected);
        if let Some(n) = selected {
            self.load_detail(info, n);
        }
        let p = pal(ui);
        let Some(n) = selected else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.2).max(20.0));
                    ui.label(RichText::new(egui::special_emojis::GITHUB.to_string()).size(40.0).color(p.text_strong));
                    ui.label(RichText::new("Pull requests & issues").size(20.0).strong().color(p.text_strong));
                    ui.label(RichText::new("Pick one on the left — review, comment, check CI and merge without leaving FoxLayers.").color(p.subtext));
                });
            });
            return out;
        };
        let rh = self.repos.entry(info.path.clone()).or_default();
        if let Some(plan) = stack::confirm(ui.ctx(), &mut rh.stack_plan) {
            if let Some((k, base)) = plan.retarget.clone() {
                self.act(
                    info,
                    k,
                    "Retargeting",
                    format!("#{k} now targets {base}"),
                    move |tok, slug| github::set_base(tok, slug, k, &base),
                );
            }
            out.push(HubAction::Run(plan.op));
            let rh = self.repos.entry(info.path.clone()).or_default();
            rh.details.clear();
            rh.pulls.at = None;
        }
        let rh = self.repos.entry(info.path.clone()).or_default();
        let is_pr = rh.kind == ListKind::Pulls;
        let busy = rh.busy.clone();
        let open_pulls = if rh.closed {
            None
        } else {
            rh.pulls.value.clone()
        };
        let default_branch = rh.default_branch.clone();
        let mut stack_plan: Option<stack::Plan> = None;
        let d = rh.details.entry(n).or_default();
        if d.loading && !d.loaded {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Spinner::new());
                });
            });
            return out;
        }
        if let Some(e) = &d.error {
            let e = e.clone();
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(RichText::new(format!("Could not load #{n}: {e}")).color(p.red));
                if ui.button("Try again").clicked() {
                    rh.details.remove(&n);
                }
            });
            return out;
        }

        // collect what the actions need before borrowing the UI
        let pull = d.pull.clone();
        let issue = d.issue.clone();
        let (title, state_txt, state_color, html, author, body) = match (&pull, &issue) {
            (Some(pr), _) => {
                let (txt, c) = pr_state(pr, p);
                (
                    pr.title.clone(),
                    txt,
                    c,
                    pr.html_url.clone(),
                    pr.user.login.clone(),
                    pr.body.clone().unwrap_or_default(),
                )
            }
            (_, Some(is)) => {
                let (txt, c) = if is.state == "open" {
                    ("Open", p.green)
                } else {
                    ("Closed", p.purple)
                };
                (
                    is.title.clone(),
                    txt,
                    c,
                    is.html_url.clone(),
                    is.user.login.clone(),
                    is.body.clone().unwrap_or_default(),
                )
            }
            _ => return out,
        };
        let mut todo: Vec<Todo> = Vec::new();

        egui::Panel::top("hub_header")
            .frame(theme::panel(p.base, 16, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("#{n}")).size(18.0).color(p.faint));
                    ui.add(egui::Label::new(RichText::new(&title).size(18.0).strong().color(p.text_strong)).truncate());
                });
                ui.horizontal(|ui| {
                    let pill = egui::Frame::new()
                        .fill(theme::alpha(state_color, 0.18))
                        .stroke(Stroke::new(1.0, theme::alpha(state_color, 0.5)))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(8, 2));
                    pill.show(ui, |ui| ui.label(RichText::new(state_txt).small().strong().color(state_color)));
                    if let Some(pr) = &pull {
                        ui.label(RichText::new(format!("{author} wants to merge")).color(p.subtext));
                        ui.label(RichText::new(&pr.head.ref_name).monospace().color(p.accent_hover))
                            .on_hover_text(&pr.head.label);
                        ui.label(RichText::new("into").color(p.subtext));
                        ui.label(RichText::new(&pr.base.ref_name).monospace().color(p.accent_hover));
                        if let (Some(a), Some(dl), Some(f)) = (pr.additions, pr.deletions, pr.changed_files) {
                            ui.label(RichText::new(format!("+{a}")).monospace().color(p.green));
                            ui.label(RichText::new(format!("−{dl}")).monospace().color(p.red));
                            ui.label(RichText::new(format!("· {f} file(s)")).color(p.faint));
                        }
                    } else {
                        ui.label(RichText::new(format!("opened by {author}")).color(p.subtext));
                    }
                });
                let labels = pull
                    .as_ref()
                    .map(|x| &x.labels)
                    .or(issue.as_ref().map(|x| &x.labels));
                if let Some(labels) = labels.filter(|l| !l.is_empty()) {
                    ui.horizontal_wrapped(|ui| {
                        for l in labels {
                            label_chip(ui, l);
                        }
                    });
                }
                if let Some(checks) = &d.checks {
                    if let Some((run, job)) = ui.horizontal(|ui| checks_summary(ui, checks)).inner {
                        todo.push(Todo::OpenRun(run, job));
                    }
                }
                ui.add_space(6.0);
                // ---- actions
                ui.horizontal(|ui| {
                    if let Some(b) = &busy {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new(format!("{b}…")).color(p.accent_hover));
                        return;
                    }
                    if let Some(pr) = &pull {
                        let open = pr.state == "open";
                        if open {
                            let conflict = pr.mergeable == Some(false) || pr.mergeable_state.as_deref() == Some("dirty");
                            let merge = ui.add_enabled(
                                !conflict && !pr.draft,
                                egui::Button::new(RichText::new("Merge ▾").strong().color(p.on_accent))
                                    .fill(p.green)
                                    .stroke(Stroke::NONE)
                                    .min_size(vec2(0.0, 28.0)),
                            );
                            let merge = if conflict {
                                merge.on_disabled_hover_text("This branch has conflicts with the base — check it out and resolve them")
                            } else if pr.draft {
                                merge.on_disabled_hover_text("Draft — mark it ready on GitHub first")
                            } else {
                                merge
                            };
                            egui::Popup::menu(&merge).show(|ui| {
                                for (m, label) in [("merge", "Create a merge commit"), ("squash", "Squash and merge"), ("rebase", "Rebase and merge")] {
                                    if ui.button(label).clicked() {
                                        todo.push(Todo::Merge(m));
                                        ui.close();
                                    }
                                }
                            });
                            let open_threads = d
                                .threads
                                .as_ref()
                                .map_or(0, |t| t.iter().filter(|t| !t.resolved).count());
                            if open_threads > 0
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("✨ Address review")
                                                .strong()
                                                .color(p.on_accent),
                                        )
                                        .fill(p.accent)
                                        .stroke(Stroke::NONE)
                                        .min_size(vec2(0.0, 28.0)),
                                    )
                                    .on_hover_text(format!(
                                        "An agent works through the {open_threads} unresolved review comment(s) on this branch and pushes to the pull request"
                                    ))
                                    .clicked()
                            {
                                todo.push(Todo::AddressReview);
                            }
                            if ui.button("✔ Approve").clicked() {
                                todo.push(Todo::Review("APPROVE"));
                            }
                            if ui.button("Request changes").on_hover_text("Uses the text in the comment box below as the reason").clicked() {
                                todo.push(Todo::Review("REQUEST_CHANGES"));
                            }
                        }
                        if ui.button(format!("{} Checkout", crate::theme::BRANCH)).on_hover_text(format!("Fetch #{n} into the local branch pr/{n} and switch to it")).clicked() {
                            todo.push(Todo::Checkout);
                        }
                        if open && ui.button("Close").clicked() {
                            todo.push(Todo::State("closed"));
                        }
                        if !open && !pr.is_merged() && ui.button("Reopen").clicked() {
                            todo.push(Todo::State("open"));
                        }
                    }
                    if let Some(is) = &issue {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("✨ Ask an agent").strong().color(p.on_accent))
                                    .fill(p.accent)
                                    .stroke(Stroke::NONE)
                                    .min_size(vec2(0.0, 28.0)),
                            )
                            .on_hover_text("Start an agent chat with this issue as its task")
                            .clicked()
                        {
                            todo.push(Todo::Agent);
                        }
                        if is.state == "open" {
                            if ui.button("Close issue").clicked() {
                                todo.push(Todo::State("closed"));
                            }
                        } else if ui.button("Reopen").clicked() {
                            todo.push(Todo::State("open"));
                        }
                    }
                    if ui.button("Open on GitHub").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&html));
                    }
                });
            });

        // ---- comment box (bottom)
        let rh = self.repos.entry(info.path.clone()).or_default();
        egui::Panel::bottom("hub_comment")
            .frame(theme::panel(p.mantle, 16, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 110.0;
                    ui.add(
                        egui::TextEdit::multiline(&mut rh.comment)
                            .hint_text("Leave a comment (Markdown)")
                            .desired_rows(2)
                            .desired_width(w)
                            .margin(vec2(10.0, 8.0)),
                    );
                    if theme::primary_button(
                        ui,
                        "Comment",
                        !rh.comment.trim().is_empty() && rh.busy.is_none(),
                    )
                    .clicked()
                    {
                        todo.push(Todo::Comment);
                    }
                });
            });

        // ---- tabs + content
        let d = rh.details.entry(n).or_default();
        egui::CentralPanel::default()
            .frame(theme::panel(p.base, 16, 8))
            .show(ui, |ui| {
                if is_pr {
                    let files = d.files.as_ref().map(|f| f.len()).unwrap_or(0);
                    let checks = d.checks.as_ref().map(|c| c.len()).unwrap_or(0);
                    let labels = [
                        "Conversation".to_string(),
                        format!("Files ({files})"),
                        format!("Checks ({checks})"),
                    ];
                    let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                    let mut idx = match rh.tab {
                        DetailTab::Conversation => 0,
                        DetailTab::Files => 1,
                        DetailTab::Checks => 2,
                    };
                    if theme::segmented(ui, &refs, &mut idx) {
                        rh.tab =
                            [DetailTab::Conversation, DetailTab::Files, DetailTab::Checks][idx];
                    }
                    ui.add_space(8.0);
                }
                let tab = if is_pr {
                    rh.tab
                } else {
                    DetailTab::Conversation
                };
                match tab {
                    DetailTab::Conversation => {
                        if let Some(pr) = pull.as_ref().filter(|pr| pr.state == "open") {
                            let chain = stack::chain(open_pulls.as_deref().unwrap_or(&[]), pr);
                            match stack::card(
                                ui,
                                info,
                                &chain,
                                pr,
                                d.below.as_ref(),
                                default_branch.as_deref(),
                            ) {
                                Some(stack::CardTodo::Open(k)) => todo.push(Todo::Open(k)),
                                Some(stack::CardTodo::Plan(plan)) => stack_plan = Some(*plan),
                                None => {}
                            }
                        }
                        if let Some(path) =
                            d.threads.as_deref().and_then(|t| review::summary(ui, t))
                        {
                            rh.tab = DetailTab::Files;
                            rh.open_files.insert(path, true);
                        }
                        conversation(ui, &author, &body, &d.comments, &d.reviews)
                    }
                    DetailTab::Files => {
                        let open = pull.as_ref().is_some_and(|p| p.state == "open");
                        for rt in review::files_view(
                            ui,
                            d.files.as_deref().unwrap_or(&[]),
                            d.threads.as_deref().unwrap_or(&[]),
                            &mut rh.open_files,
                            &mut rh.review,
                            open,
                        ) {
                            todo.push(Todo::ReviewAct(rt));
                        }
                    }
                    DetailTab::Checks => {
                        if let Some((run, job)) =
                            checks_list(ui, d.checks.as_deref().unwrap_or(&[]))
                        {
                            todo.push(Todo::OpenRun(run, job));
                        }
                    }
                }
            });

        // ---- run what was clicked
        for t in todo {
            let comment = self
                .repos
                .get(&info.path)
                .map(|r| r.comment.trim().to_string())
                .unwrap_or_default();
            match t {
                Todo::Merge(method) => self.act(
                    info,
                    n,
                    "Merging",
                    format!("Merged #{n}"),
                    move |tok, slug| github::merge_pull(tok, slug, n, method),
                ),
                Todo::Review(event) => {
                    let done = if event == "APPROVE" {
                        format!("Approved #{n}")
                    } else {
                        format!("Requested changes on #{n}")
                    };
                    if event == "REQUEST_CHANGES" && comment.is_empty() {
                        out.push(HubAction::Notify(
                            "Write what should change in the comment box first".into(),
                            false,
                        ));
                    } else {
                        self.act(info, n, "Sending review", done, move |tok, slug| {
                            github::submit_review(tok, slug, n, event, &comment)
                        });
                    }
                }
                Todo::Comment => self.act(
                    info,
                    n,
                    "Posting comment",
                    format!("Commented on #{n}"),
                    move |tok, slug| github::add_comment(tok, slug, n, &comment),
                ),
                Todo::State(s) => {
                    let done =
                        format!("{} #{n}", if s == "closed" { "Closed" } else { "Reopened" });
                    self.act(info, n, "Updating", done, move |tok, slug| {
                        github::set_state(tok, slug, n, s)
                    });
                }
                Todo::Checkout => {
                    if let Some(remote) = &info.remote {
                        out.push(HubAction::CheckoutPr {
                            number: n,
                            remote: remote.clone(),
                        });
                    }
                }
                Todo::OpenRun(run, job) => self.open_run(&info.path, run, job),
                Todo::Open(k) => {
                    let rh = self.repos.entry(info.path.clone()).or_default();
                    rh.selected = Some(k);
                    rh.tab = DetailTab::Conversation;
                }
                Todo::ReviewAct(rt) => {
                    let sha = pull
                        .as_ref()
                        .map(|p| p.head.sha.clone())
                        .unwrap_or_default();
                    match rt {
                        review::ReviewTodo::Comment {
                            path,
                            side,
                            line,
                            body,
                        } => self.act(
                            info,
                            n,
                            "Posting comment",
                            format!("Commented on {path}:{line}"),
                            move |tok, slug| {
                                github::add_review_comment(
                                    tok, slug, n, &sha, &path, line, &side, &body,
                                )
                            },
                        ),
                        review::ReviewTodo::Reply { comment, body } => {
                            self.act(info, n, "Replying", "Replied".into(), move |tok, slug| {
                                github::reply_review_comment(tok, slug, n, comment, &body)
                            })
                        }
                        review::ReviewTodo::Resolve { thread, resolve } => self.act(
                            info,
                            n,
                            if resolve { "Resolving" } else { "Reopening" },
                            if resolve {
                                "Conversation resolved".into()
                            } else {
                                "Conversation reopened".into()
                            },
                            move |tok, _| github::resolve_thread(tok, &thread, resolve),
                        ),
                    }
                }
                Todo::AddressReview => {
                    let threads = self
                        .repos
                        .get(&info.path)
                        .and_then(|r| r.details.get(&n))
                        .and_then(|d| d.threads.clone())
                        .unwrap_or_default();
                    if let Some(pr) = &pull {
                        let prompt =
                            review::address_prompt(n, &pr.title, &pr.head.ref_name, &threads);
                        let same_repo = info.slug.as_deref().is_some_and(|slug| {
                            pr.head.label.split(':').next() == slug.split('/').next()
                        });
                        match (&info.remote, same_repo) {
                            (Some(remote), true) => out.push(HubAction::StartAgentOn {
                                prompt,
                                remote: remote.clone(),
                                branch: pr.head.ref_name.clone(),
                                pr: Some(n),
                            }),
                            // a fork's branch: the agent works on a new branch instead
                            _ => out.push(HubAction::StartAgent { prompt }),
                        }
                    }
                }
                Todo::Agent => {
                    out.push(HubAction::StartAgent {
                        prompt: format!(
                            "Resolve GitHub issue #{n}: {title}\n\n{body}\n\nWhen you are done, summarise the change. The pull request should say \"Fixes #{n}\"."
                        ),
                    });
                }
            }
        }
        if let Some(plan) = stack_plan {
            self.repos.entry(info.path.clone()).or_default().stack_plan = Some(plan);
        }
        out
    }
}

#[cfg(debug_assertions)]
impl Hub {
    /// Dev only (`FOXGIT_DEMO=hubfake`): made-up pull requests for layout checks, no network.
    pub fn demo_fill(&mut self, repo: &std::path::Path) {
        let now = chrono::Utc::now();
        let t = |h: i64| (now - chrono::Duration::hours(h)).to_rfc3339();
        let pr = |n: u64, title: &str, user: &str, head: &str, draft: bool, h: i64| {
            serde_json::json!({
                "number": n, "title": title, "body": "Adds **currency** support to prices.\n\n- formats with the locale\n- keeps two decimals\n\nFixes #12",
                "state": "open", "draft": draft, "user": {"login": user}, "html_url": "https://github.com/example/web-app/pull/1",
                "head": {"ref": head, "sha": "abc123", "label": format!("{user}:{head}")},
                "base": {"ref": "main", "sha": "def456", "label": "example:main"},
                "updated_at": t(h), "mergeable": true, "mergeable_state": "clean",
                "additions": 42, "deletions": 7, "changed_files": 3,
                "labels": [{"name": "enhancement", "color": "a2eeef"}, {"name": "ui", "color": "d876e3"}]
            })
        };
        let stacked = |n: u64, title: &str, head: &str, base: &str, h: i64| {
            let mut v = pr(n, title, "nok", head, false, h);
            v["head"]["label"] = format!("example-org:{head}").into();
            v["base"] = serde_json::json!({"ref": base, "sha": "abc123", "label": format!("example-org:{base}")});
            v
        };
        let mut pulls: Vec<Pull> = serde_json::from_value(serde_json::json!([
            stacked(
                16,
                "Currency picker in settings",
                "feature/currency-settings",
                "feature/currency-cart",
                1
            ),
            stacked(
                15,
                "Use the currency in the cart",
                "feature/currency-cart",
                "feature/currency",
                1
            ),
            pr(
                14,
                "Show the currency next to prices",
                "nok",
                "feature/currency",
                false,
                2
            ),
            pr(
                13,
                "Dark mode for the checkout page",
                "mali",
                "feature/dark-checkout",
                true,
                26
            ),
            pr(
                11,
                "Bump vite from 5.1 to 5.4",
                "dependabot",
                "deps/vite",
                false,
                80
            ),
        ]))
        .unwrap();
        if let Some(p) = pulls.iter_mut().find(|p| p.number == 14) {
            p.head.label = "example-org:feature/currency".into();
        }
        let detail = Detail {
            pull: pulls.iter().find(|p| p.number == 14).cloned(),
            issue: None,
            files: Some(
                serde_json::from_value(serde_json::json!([
                    {"filename": "src.js", "status": "modified", "additions": 3, "deletions": 1,
                     "patch": "@@ -1,5 +1,5 @@\n-export const price = (p) => {\n-  return p.toFixed(2)\n+export const price = (p, cur = \"THB\") => {\n+  return `${p.toFixed(2)} ${cur}`\n }\n \n export const total = (items) => items.length"},
                    {"filename": "README.md", "status": "modified", "additions": 2, "deletions": 0, "patch": "@@ -3,3 +3,5 @@\n Run `pnpm dev`.\n+\n+Prices show their currency."},
                    {"filename": "assets/logo.png", "status": "added", "additions": 0, "deletions": 0}
                ]))
                .unwrap(),
            ),
            comments: serde_json::from_value(serde_json::json!([
                {"user": {"login": "mali"}, "body": "Looks good — can we default to the user's locale?", "created_at": t(1)},
            ]))
            .unwrap(),
            reviews: serde_json::from_value(serde_json::json!([
                {"user": {"login": "krit"}, "body": "", "state": "APPROVED", "submitted_at": t(0)},
            ]))
            .unwrap(),
            checks: Some(vec![
                Check { name: "build (ubuntu)".into(), state: CheckState::Success, url: None },
                Check { name: "build (macos)".into(), state: CheckState::Success, url: None },
                Check { name: "test".into(), state: CheckState::Failure, url: None },
                Check { name: "deploy preview".into(), state: CheckState::Pending, url: None },
            ]),
            threads: Some(vec![
                github::Thread {
                    id: "T1".into(),
                    resolved: false,
                    outdated: false,
                    path: "src.js".into(),
                    line: Some(2),
                    original_line: Some(2),
                    side: "RIGHT".into(),
                    comments: vec![
                        github::ThreadComment { id: 1, author: "mali".into(), body: "Can we take the currency from the user's locale instead of hard-coding `THB`?".into(), created: t(3) },
                        github::ThreadComment { id: 2, author: "nok".into(), body: "Good idea — `Intl.NumberFormat` can do it.".into(), created: t(2) },
                    ],
                },
                github::Thread {
                    id: "T2".into(),
                    resolved: true,
                    outdated: false,
                    path: "README.md".into(),
                    line: Some(5),
                    original_line: Some(5),
                    side: "RIGHT".into(),
                    comments: vec![github::ThreadComment { id: 3, author: "krit".into(), body: "Typo".into(), created: t(5) }],
                },
            ]),
            below: None,
            loading: false,
            error: None,
            loaded: true,
        };
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        rh.pulls = Loadable {
            value: Some(pulls),
            loading: false,
            error: None,
            at: Some(Instant::now()),
        };
        rh.issues.at = Some(Instant::now());
        rh.issues.value = Some(Vec::new());
        rh.asked_default = true;
        rh.meta = Loadable {
            value: Some(github::PrMeta {
                people: vec!["mali".into(), "nok".into(), "krit".into(), "somchai".into()],
                labels: serde_json::from_value(serde_json::json!([
                    {"name": "bug", "color": "d73a4a"},
                    {"name": "enhancement", "color": "a2eeef"},
                    {"name": "ui", "color": "d876e3"},
                    {"name": "needs review", "color": "fbca04"}
                ]))
                .unwrap(),
                milestones: vec![(3, "v1.2".into()), (4, "v2.0".into())],
                issues: vec![
                    (12, "Prices show without currency".into()),
                    (15, "Hero image is blurry on retina".into()),
                ],
            }),
            loading: false,
            error: None,
            at: Some(Instant::now()),
        };
        rh.selected = Some(14);
        rh.details.insert(14, detail);
    }

    /// Dev only: passing checks for a commit (no network).
    pub fn demo_ci(&mut self, sha: &str) {
        let l = self.commit_checks.entry(sha.to_string()).or_default();
        l.value = Some(vec![Check {
            name: "build".into(),
            state: CheckState::Success,
            url: None,
        }]);
        l.at = Some(Instant::now());
    }

    /// The open New pull request form, filled in (preview, reviewers, labels, milestone).
    pub fn demo_form(&mut self) {
        if let Some(f) = &mut self.create {
            f.preview = true;
            f.reviewers = vec!["nok".into()];
            f.assignees = vec!["mali".into()];
            f.labels = vec!["enhancement".into(), "ui".into()];
            f.milestone = Some(3);
            f.show_commits = true;
            f.show_files = true;
            f.body.push_str(
                "\nCloses #12\n\nSee **the design** in `hero.fig` and https://example.com/spec.\n",
            );
            f.body_auto = false;
        }
    }

    /// `FOXGIT_DEMO=actions[:running|dispatch]`: made-up workflow runs and a log.
    pub fn demo_actions(&mut self, repo: &std::path::Path, arg: &str) {
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        rh.kind = ListKind::Actions;
        rh.asked_default = true;
        self.actions.demo(repo, arg);
    }

    pub fn demo_releases(&mut self, repo: &std::path::Path, arg: &str) {
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        rh.kind = ListKind::Releases;
        rh.asked_default = true;
        rh.default_branch = Some("main".into());
        self.releases.demo(repo, arg);
    }

    pub fn demo_tab(&mut self, repo: &std::path::Path, tab: &str) {
        let rh = self.repos.entry(repo.to_path_buf()).or_default();
        rh.tab = match tab {
            "files" => DetailTab::Files,
            "checks" => DetailTab::Checks,
            _ => DetailTab::Conversation,
        };
        if tab == "stack" {
            rh.default_branch = Some("main".into());
            let merged: Pull = serde_json::from_value(serde_json::json!({
                "number": 10, "title": "Prices module", "state": "closed", "user": {"login": "nok"},
                "html_url": "", "merged_at": "2026-11-29T10:00:00Z",
                "head": {"ref": "feature/prices", "sha": "abc123", "label": "nok:feature/prices"},
                "base": {"ref": "main", "sha": "def456", "label": "example:main"},
            }))
            .unwrap();
            if let Some(d) = rh.details.get_mut(&14) {
                d.below = Some(merged);
            }
        }
    }
}

enum Todo {
    Merge(&'static str),
    Review(&'static str),
    Comment,
    State(&'static str),
    Checkout,
    Agent,
    OpenRun(u64, Option<u64>),
    ReviewAct(review::ReviewTodo),
    AddressReview,
    /// Show another pull request (from the stack card).
    Open(u64),
}

/// The "From" list: `head` first, then the remote's branches, then local-only branches. Local
/// branches whose commits differ from the remote's (or that aren't on it) are pushed first.
fn head_options(
    head: &str,
    needs_push: bool,
    remote: &[String],
    locals: &[LocalInfo],
) -> Vec<HeadOpt> {
    let mut out: Vec<HeadOpt> = Vec::new();
    let names = std::iter::once(head)
        .chain(remote.iter().map(String::as_str))
        .chain(locals.iter().map(|l| l.name.as_str()));
    for name in names {
        if out.iter().any(|h| h.name == name) {
            continue;
        }
        let on_remote = remote.iter().any(|b| b == name);
        let pushed = locals
            .iter()
            .find(|l| l.name == name)
            .is_none_or(|l| l.pushed);
        out.push(HeadOpt {
            name: name.to_string(),
            on_remote,
            push: !on_remote || !pushed || (name == head && needs_push),
        });
    }
    out
}

/// The filter at the top of the New pull request form's branch lists: has the keyboard while the
/// list is open (unless the pointer is pressing something), so typing narrows it at once.
/// True when Enter was pressed in it — the caller picks the first branch shown.
fn filter_field(ui: &mut egui::Ui, text: &mut String) -> bool {
    let r = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text("🔍  Filter branches")
            .desired_width(f32::INFINITY),
    );
    if !r.has_focus() && !r.lost_focus() && !ui.input(|i| i.pointer.any_down()) {
        r.request_focus();
    }
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// Base for a new pull request: the one asked for, else GitHub's default branch, else a usual
/// name, else the first remote branch — never the head itself.
fn pick_base(
    asked: Option<&str>,
    default: Option<&str>,
    branches: &[String],
    head: &str,
) -> String {
    asked
        .filter(|b| *b != head)
        .map(String::from)
        .or_else(|| default.filter(|b| *b != head).map(String::from))
        .or_else(|| {
            ["main", "master", "develop"]
                .iter()
                .find(|b| **b != head && branches.iter().any(|x| x == *b))
                .map(|b| b.to_string())
        })
        .or_else(|| branches.iter().find(|b| *b != head).cloned())
        .unwrap_or_else(|| "main".into())
}

fn hex_color(hex: &str) -> Color32 {
    let c = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x8b949e);
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// A sidebar section of the new pull request form (Reviewers / Assignees / Labels): heading
/// with a ⚙ menu of checkable options, and the picked ones below.
#[allow(clippy::too_many_arguments)]
fn side_picker(
    ui: &mut egui::Ui,
    title: &str,
    empty: &str,
    picked: &mut Vec<String>,
    options: &[String],
    filter: &mut String,
    state: &str,
    colors: Option<&[(String, Color32)]>,
    yourself: Option<&str>,
) {
    let p = pal(ui);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(p.subtext));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = ui
                .small_button("⚙")
                .on_hover_text(format!("Edit {}", title.to_lowercase()));
            egui::Popup::menu(&r)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(240.0);
                    ui.add(
                        egui::TextEdit::singleline(filter)
                            .hint_text("🔍  Filter")
                            .desired_width(f32::INFINITY),
                    );
                    if !state.is_empty() {
                        ui.label(RichText::new(state).weak());
                    }
                    let q = filter.trim().to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for o in options
                                .iter()
                                .filter(|o| q.is_empty() || o.to_lowercase().contains(&q))
                            {
                                let mut on = picked.contains(o);
                                if ui.checkbox(&mut on, o.as_str()).changed() {
                                    if on {
                                        picked.push(o.clone());
                                    } else {
                                        picked.retain(|x| x != o);
                                    }
                                }
                            }
                        });
                });
        });
    });
    if picked.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(empty).small().color(p.faint));
            if let Some(me) = yourself {
                if ui
                    .link(RichText::new("— assign yourself").small())
                    .clicked()
                {
                    picked.push(me.to_string());
                }
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            let mut drop = None;
            for (i, name) in picked.iter().enumerate() {
                let color = colors.and_then(|c| c.iter().find(|x| &x.0 == name).map(|x| x.1));
                let r = match color {
                    Some(c) => {
                        egui::Frame::new()
                            .fill(theme::alpha(c, 0.25))
                            .stroke(egui::Stroke::new(1.0, theme::alpha(c, 0.7)))
                            .corner_radius(9.0)
                            .inner_margin(egui::Margin::symmetric(7, 1))
                            .show(ui, |ui| {
                                ui.label(RichText::new(name).small().color(p.text_strong))
                            })
                            .response
                    }
                    None => {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            theme::paint_avatar(ui.painter(), rect.center(), 8.0, name);
                            ui.label(RichText::new(name).small().color(p.text))
                        })
                        .response
                    }
                };
                if r.interact(Sense::click())
                    .on_hover_text("Click to remove")
                    .clicked()
                {
                    drop = Some(i);
                }
            }
            if let Some(i) = drop {
                picked.remove(i);
            }
        });
    }
    ui.separator();
}

/// The open pull request whose head is `branch`, if the list is loaded.
fn pr_for_branch(rh: &RepoHub, branch: &str) -> Option<u64> {
    rh.pulls
        .value
        .as_ref()?
        .iter()
        .find(|p| p.head.ref_name == branch && p.state == "open")
        .map(|p| p.number)
}

fn label_chip(ui: &mut egui::Ui, l: &github::Label) {
    let c = u32::from_str_radix(l.color.trim_start_matches('#'), 16).unwrap_or(0x8b949e);
    let color = Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    egui::Frame::new()
        .fill(theme::alpha(color, 0.22))
        .stroke(Stroke::new(1.0, theme::alpha(color, 0.6)))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(&l.name).small().color(pal(ui).text_strong));
        });
}

fn set<T>(l: &mut Loadable<T>, r: Result<T, String>) {
    l.loading = false;
    l.at = Some(Instant::now());
    match r {
        Ok(v) => {
            l.value = Some(v);
            l.error = None;
        }
        Err(e) => l.error = Some(e),
    }
}

/// The title GitHub suggests for a branch: dashes / underscores become spaces, first letter
/// upper case, the rest kept (`feature/fix-bug` → `Feature/fix bug`).
pub(crate) fn title_from_branch(b: &str) -> String {
    let t = b.replace(['-', '_'], " ");
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// "3h ago" from an ISO-8601 timestamp.
pub fn ago(ts: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(ts) else {
        return String::new();
    };
    let s = (chrono::Utc::now() - t.with_timezone(&chrono::Utc))
        .num_seconds()
        .max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        86400..=2_591_999 => format!("{}d ago", s / 86400),
        _ => t.format("%d %b %Y").to_string(),
    }
}

fn pr_icon(pr: &Pull, p: &theme::Palette) -> (&'static str, Color32) {
    if pr.is_merged() {
        ("✔", p.purple)
    } else if pr.state != "open" {
        ("×", p.red)
    } else if pr.draft {
        ("●", p.faint)
    } else {
        ("●", p.green)
    }
}

fn pr_state(pr: &Pull, p: &theme::Palette) -> (&'static str, Color32) {
    if pr.is_merged() {
        ("Merged", p.purple)
    } else if pr.state != "open" {
        ("Closed", p.red)
    } else if pr.draft {
        ("Draft", p.faint)
    } else {
        ("Open", p.green)
    }
}

fn list_row(
    ui: &mut egui::Ui,
    icon: &str,
    color: Color32,
    title: &str,
    sub: &str,
    selected: bool,
) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8.0, p.selection);
        painter.rect_filled(
            Rect::from_min_size(rect.left_top() + vec2(0.0, 9.0), vec2(3.0, 28.0)),
            1.5,
            p.accent,
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    painter.text(
        pos2(rect.left() + 15.0, rect.top() + 15.0),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(12.0),
        color,
    );
    let clip = Rect::from_min_max(
        pos2(rect.left() + 28.0, rect.top()),
        pos2(rect.right() - 6.0, rect.bottom()),
    )
    .intersect(ui.clip_rect());
    let tp = painter.with_clip_rect(clip);
    tp.text(
        pos2(rect.left() + 28.0, rect.top() + 15.0),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        if selected { p.sel_text } else { p.text_strong },
    );
    tp.text(
        pos2(rect.left() + 28.0, rect.top() + 33.0),
        egui::Align2::LEFT_CENTER,
        sub,
        FontId::proportional(11.0),
        p.faint,
    );
    resp.on_hover_text(title)
}

pub fn check_icon(s: CheckState, p: &theme::Palette) -> (&'static str, Color32) {
    match s {
        CheckState::Success => ("✔", p.green),
        CheckState::Failure => ("×", p.red),
        CheckState::Pending => ("●", p.yellow),
        CheckState::Neutral => ("●", p.faint),
    }
}

/// "✔ 5  ✕ 1  ● 2" with a popup listing every check. Returns the GitHub Actions run (and job)
/// to show when one of them was clicked.
pub fn checks_summary(ui: &mut egui::Ui, checks: &[Check]) -> Option<(u64, Option<u64>)> {
    let p = pal(ui);
    if checks.is_empty() {
        ui.label(RichText::new("No CI checks").small().color(p.faint));
        return None;
    }
    let count = |s| checks.iter().filter(|c| c.state == s).count();
    let (ok, bad, wait) = (
        count(CheckState::Success),
        count(CheckState::Failure),
        count(CheckState::Pending),
    );
    let mut job = egui::text::LayoutJob::default();
    let f = FontId::proportional(12.5);
    let mut add =
        |t: String, c: Color32| job.append(&t, 0.0, egui::TextFormat::simple(f.clone(), c));
    add("CI  ".into(), p.subtext);
    if ok > 0 {
        add(format!("✔ {ok}  "), p.green);
    }
    if bad > 0 {
        add(format!("× {bad}  "), p.red);
    }
    if wait > 0 {
        add(format!("● {wait} running"), p.yellow);
    }
    let r = ui
        .add(egui::Button::new(job).frame(false))
        .on_hover_text("Show every check");
    let mut open = None;
    egui::Popup::menu(&r).show(|ui| {
        ui.set_min_width(300.0);
        open = checks_list(ui, checks);
        if open.is_some() {
            ui.close();
        }
    });
    open
}

/// Every check; a GitHub Actions one has **Open** (in FoxLayers → its run is returned).
fn checks_list(ui: &mut egui::Ui, checks: &[Check]) -> Option<(u64, Option<u64>)> {
    let p = pal(ui);
    if checks.is_empty() {
        ui.label(RichText::new("No CI checks reported for this commit.").color(p.faint));
        return None;
    }
    let mut open = None;
    egui::ScrollArea::vertical()
        .id_salt("checks_list")
        .show(ui, |ui| {
            for c in checks {
                ui.horizontal(|ui| {
                    let (icon, color) = check_icon(c.state, p);
                    ui.label(RichText::new(icon).color(color));
                    ui.label(RichText::new(&c.name).color(p.text));
                    if let Some(u) = &c.url {
                        if let Some(run) = actions::parse_run_url(u) {
                            if ui
                                .link(RichText::new("Open").small())
                                .on_hover_text("Jobs, steps and the log, in FoxLayers")
                                .clicked()
                            {
                                open = Some(run);
                            }
                        }
                        if ui
                            .link(RichText::new("↗").small())
                            .on_hover_text("Open on the web")
                            .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                        }
                    }
                });
            }
        });
    open
}

/// (time, author, text, review verdict) of one conversation entry.
type Entry = (String, String, String, Option<(&'static str, Color32)>);

fn conversation(
    ui: &mut egui::Ui,
    author: &str,
    body: &str,
    comments: &[Comment],
    reviews: &[Review],
) {
    let p = pal(ui);
    // the description, then comments and reviews in time order
    let mut items: Vec<Entry> = Vec::new();
    for c in comments {
        items.push((
            c.created_at.clone(),
            c.user.login.clone(),
            c.body.clone().unwrap_or_default(),
            None,
        ));
    }
    for r in reviews {
        let tag = match r.state.as_str() {
            "APPROVED" => Some(("approved", p.green)),
            "CHANGES_REQUESTED" => Some(("requested changes", p.red)),
            "COMMENTED" => Some(("reviewed", p.subtext)),
            _ => None,
        };
        let body = r.body.clone().unwrap_or_default();
        if tag.is_some() || !body.trim().is_empty() {
            items.push((
                r.submitted_at.clone().unwrap_or_default(),
                r.user.login.clone(),
                body,
                tag,
            ));
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            bubble(
                ui,
                author,
                "",
                if body.trim().is_empty() {
                    "No description provided."
                } else {
                    body
                },
                None,
            );
            for (when, who, text, tag) in &items {
                bubble(ui, who, when, text, *tag);
            }
            if items.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("No comments yet.").color(p.faint));
            }
        });
}

fn bubble(ui: &mut egui::Ui, who: &str, when: &str, text: &str, tag: Option<(&str, Color32)>) {
    let p = pal(ui);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        theme::paint_avatar(ui.painter(), r.center(), 10.0, who);
        ui.label(RichText::new(who).strong().color(p.text_strong));
        if let Some((t, c)) = tag {
            ui.label(RichText::new(t).color(c));
        }
        if !when.is_empty() {
            ui.label(RichText::new(ago(when)).small().color(p.faint));
        }
    });
    // bots' reports are mostly HTML comments; nothing left → no box
    if !crate::markdown::strip_html(text).trim().is_empty() {
        egui::Frame::new()
            .fill(p.surface0)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                crate::markdown::show(ui, text);
                if ui.rect_contains_pointer(ui.min_rect().expand(8.0)) {
                    ui.add_space(2.0);
                    if ui
                        .small_button("Copy")
                        .on_hover_text("Copy the original Markdown")
                        .clicked()
                    {
                        ui.ctx().copy_text(text.to_string());
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The New pull request form's branch list (a ComboBox) stays open when its filter is
    /// clicked, takes typing, and Enter picks the first branch shown — driven with real events.
    #[test]
    fn branch_list_filter_can_be_clicked_and_typed_in() {
        use egui::{Event, PointerButton, Popup};
        use std::cell::{Cell, RefCell};
        let ctx = egui::Context::default();
        let branches = ["develop", "feature/core", "main"];
        let filter = RefCell::new(String::new());
        let picked = RefCell::new(None::<String>);
        let (button, field) = (Cell::new(Rect::NOTHING), Cell::new(Rect::NOTHING));
        let frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 500.0))),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                let r = egui::ComboBox::from_id_salt("t_base")
                    .selected_text("develop")
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| {
                        let mut f = filter.borrow_mut();
                        let enter = filter_field(ui, &mut f);
                        field.set(ui.min_rect());
                        let q = f.trim().to_lowercase();
                        for b in branches.iter().filter(|b| b.contains(&q)) {
                            if ui.selectable_label(false, *b).clicked() || enter {
                                *picked.borrow_mut() = Some(b.to_string());
                                ui.close();
                                break;
                            }
                        }
                    });
                button.set(r.response.rect);
            });
            out.drop_without_applying_deltas();
        };
        let click = |pos| {
            frame(vec![Event::PointerMoved(pos)]);
            frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }]);
            frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }]);
        };
        frame(vec![]);
        click(button.get().center());
        frame(vec![]);
        assert!(Popup::is_any_open(&ctx), "the list opened");
        // a click in the filter (its top row) leaves the list open
        let f = field.get();
        click(pos2(f.center().x, f.top() + 8.0));
        frame(vec![]);
        assert!(
            Popup::is_any_open(&ctx),
            "clicking the filter closed the list"
        );
        frame(vec![Event::Text("feat".into())]);
        assert_eq!(*filter.borrow(), "feat");
        let enter = |pressed| Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(vec![enter(true), enter(false)]);
        frame(vec![]);
        assert_eq!(picked.borrow().as_deref(), Some("feature/core"));
        assert!(!Popup::is_any_open(&ctx), "picking closes the list");
    }

    #[test]
    fn pull_request_from_and_into_choices() {
        let remote: Vec<String> = ["develop", "feature/a", "main"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let locals = vec![
            LocalInfo {
                name: "feature/a".into(),
                pushed: false,
            },
            LocalInfo {
                name: "main".into(),
                pushed: true,
            },
            LocalInfo {
                name: "wip".into(),
                pushed: false,
            },
        ];
        let h = head_options("feature/a", false, &remote, &locals);
        let got: Vec<(&str, bool, bool)> = h
            .iter()
            .map(|x| (x.name.as_str(), x.on_remote, x.push))
            .collect();
        assert_eq!(
            got,
            [
                ("feature/a", true, true), // local commits not on the remote yet
                ("develop", true, false),  // remote only: nothing to push
                ("main", true, false),     // same commit on both sides
                ("wip", false, true),      // local only
            ]
        );
        assert_eq!(
            pick_base(None, Some("develop"), &remote, "feature/a"),
            "develop"
        );
        assert_eq!(pick_base(None, Some("develop"), &remote, "develop"), "main");
        assert_eq!(
            pick_base(Some("feature/a"), None, &remote, "feature/a"),
            "main"
        );
    }

    #[test]
    fn branch_titles() {
        assert_eq!(
            title_from_branch("feature/login-timeout"),
            "Feature/login timeout"
        );
        assert_eq!(title_from_branch("fix_crash-12ab"), "Fix crash 12ab");
    }

    #[test]
    fn relative_times() {
        let now = chrono::Utc::now();
        assert_eq!(
            ago(&(now - chrono::Duration::seconds(30)).to_rfc3339()),
            "just now"
        );
        assert_eq!(
            ago(&(now - chrono::Duration::minutes(5)).to_rfc3339()),
            "5m ago"
        );
        assert_eq!(
            ago(&(now - chrono::Duration::hours(3)).to_rfc3339()),
            "3h ago"
        );
        assert_eq!(ago("garbage"), "");
    }
}
