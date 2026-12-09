//! GitHub Actions inside FoxLayers (GitHub mode → Actions): the repository's workflow runs (filter
//! by workflow, branch, text), a run's jobs and their steps with the job log split by step
//! (groups folded like on github.com, ANSI colours, find), re-run (all / failed / one job),
//! cancel, **Run workflow** (`workflow_dispatch` with the inputs read from the workflow file),
//! artifact downloads, ✨ Fix with agent for a failed run, and watching the CI of a push (a
//! notification when it ends). A child of `hub` for its plumbing (`Loadable`, `spawn`, rows).

use super::{ago, err, list_row, set, spawn, HubAction, Loadable, Msg, RepoInfo};
use crate::github::{self, Artifact, Job, RunState, Step, Workflow, WorkflowRun};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense, Stroke};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use yaml_rust2::{Yaml, YamlLoader};

/// Runs list refresh while something runs / when everything is done.
const ACTIVE_TTL: Duration = Duration::from_secs(10);
const IDLE_TTL: Duration = Duration::from_secs(60);
/// Jobs of the open run while it runs.
const JOBS_TTL: Duration = Duration::from_secs(6);
const ROW_H: f32 = 19.0;

// ---------------------------------------------------------------------------- state

pub(super) enum Event {
    Workflows {
        repo: PathBuf,
        result: Result<Vec<Workflow>, String>,
    },
    Runs {
        repo: PathBuf,
        filter: Filter,
        result: Result<Vec<WorkflowRun>, String>,
    },
    Run {
        repo: PathBuf,
        id: u64,
        result: Result<Box<WorkflowRun>, String>,
    },
    Jobs {
        repo: PathBuf,
        run: u64,
        result: Result<Vec<Job>, String>,
    },
    Artifacts {
        repo: PathBuf,
        run: u64,
        result: Result<Vec<Artifact>, String>,
    },
    Log {
        repo: PathBuf,
        job: u64,
        result: Result<String, String>,
    },
    Done {
        repo: PathBuf,
        run: Option<u64>,
        result: Result<String, String>,
    },
    Watch {
        id: u64,
        result: Result<Vec<WorkflowRun>, String>,
    },
}

/// Which runs the list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Filter {
    workflow: Option<u64>,
    branch: Option<String>,
}

#[derive(Default)]
struct RepoActions {
    workflows: Loadable<Vec<Workflow>>,
    runs: Loadable<Vec<WorkflowRun>>,
    /// The filter the loaded `runs` belong to.
    loaded_for: Filter,
    workflow: Option<u64>,
    this_branch: bool,
    text: String,
    /// Runs by id (from the list, or loaded one by one when opened from a check).
    known: HashMap<u64, WorkflowRun>,
    run_loading: HashSet<u64>,
    run_at: HashMap<u64, Instant>,
    selected: Option<u64>,
    jobs: HashMap<u64, Loadable<Vec<Job>>>,
    artifacts: HashMap<u64, Loadable<Vec<Artifact>>>,
    /// Run → the job shown.
    job: HashMap<u64, u64>,
    logs: HashMap<u64, LogState>,
    busy: Option<String>,
    /// Look at the list again then (a dispatched run takes a moment to show up).
    reload_at: Option<Instant>,
    /// ✨ Fix with agent waits for this (run, job)'s log.
    fix: Option<(u64, u64)>,
}

enum LogState {
    Loading,
    Failed(String),
    Ready(Box<LogView>),
}

/// The CI of a push being watched: a notification when its runs end.
struct Watch {
    id: u64,
    repo: PathBuf,
    slug: String,
    token: String,
    branch: String,
    sha: String,
    since: Instant,
    next: Instant,
    loading: bool,
}

/// Run workflow (workflow_dispatch) form.
struct DispatchForm {
    repo: PathBuf,
    slug: String,
    token: String,
    remote: Option<String>,
    workflows: Vec<Workflow>,
    pick: usize,
    git_ref: String,
    refs: Vec<String>,
    /// Inputs of the picked workflow at `git_ref` (`None` = no workflow_dispatch trigger).
    inputs: Option<Vec<Input>>,
    parsed_for: Option<(usize, String)>,
    values: HashMap<String, String>,
    sending: bool,
    error: Option<String>,
}

pub(super) struct Actions {
    repos: HashMap<PathBuf, RepoActions>,
    watches: Vec<Watch>,
    next_watch: u64,
    dispatch: Option<DispatchForm>,
    tx: Sender<Msg>,
    ctx: egui::Context,
    /// CI of a push ended: (text, passed) — the app shows a system notification too.
    alerts: Vec<(String, bool)>,
}

fn a_spawn(tx: &Sender<Msg>, ctx: &egui::Context, job: impl FnOnce() -> Event + Send + 'static) {
    spawn(tx, ctx, move || Msg::Actions(job()));
}

fn due<T>(l: &Loadable<T>, ttl: Duration) -> bool {
    !l.loading && l.error.is_none() && l.at.is_none_or(|t| t.elapsed() > ttl)
}

impl Actions {
    /// Runs in progress among the loaded ones (the menu's "● 1 running").
    pub(super) fn running(&self, repo: &std::path::Path) -> usize {
        self.repos
            .get(repo)
            .and_then(|r| r.runs.value.as_ref())
            .map_or(0, |v| v.iter().filter(|r| !r.state().done()).count())
    }

    /// Only the current branch's runs (the menu's "CI of <branch>"), or all.
    pub(super) fn set_this_branch(&mut self, repo: &std::path::Path, on: bool) {
        self.repos
            .entry(repo.to_path_buf())
            .or_default()
            .this_branch = on;
    }

    pub(super) fn this_branch(&self, repo: &std::path::Path) -> bool {
        self.repos.get(repo).is_some_and(|r| r.this_branch)
    }

    pub(super) fn new(tx: Sender<Msg>, ctx: egui::Context) -> Self {
        Self {
            repos: HashMap::new(),
            watches: Vec::new(),
            next_watch: 1,
            dispatch: None,
            tx,
            ctx,
            alerts: Vec::new(),
        }
    }

    // ------------------------------------------------------------------ background results

    pub(super) fn on_event(&mut self, e: Event, notes: &mut Vec<(String, bool)>) {
        match e {
            Event::Workflows { repo, result } => {
                set(&mut self.repos.entry(repo).or_default().workflows, result);
            }
            Event::Runs {
                repo,
                filter,
                result,
            } => {
                let ra = self.repos.entry(repo).or_default();
                if filter == ra.loaded_for {
                    if let Ok(runs) = &result {
                        for r in runs {
                            ra.known.insert(r.id, r.clone());
                        }
                    }
                    set(&mut ra.runs, result);
                }
            }
            Event::Run { repo, id, result } => {
                let ra = self.repos.entry(repo).or_default();
                ra.run_loading.remove(&id);
                ra.run_at.insert(id, Instant::now());
                match result {
                    Ok(r) => {
                        if let Some(list) = &mut ra.runs.value {
                            if let Some(x) = list.iter_mut().find(|x| x.id == r.id) {
                                *x = (*r).clone();
                            }
                        }
                        ra.known.insert(r.id, *r);
                    }
                    Err(e) => notes.push((format!("Could not load the run: {e}"), false)),
                }
            }
            Event::Jobs { repo, run, result } => {
                let ra = self.repos.entry(repo).or_default();
                set(ra.jobs.entry(run).or_default(), result);
            }
            Event::Artifacts { repo, run, result } => {
                let ra = self.repos.entry(repo).or_default();
                set(ra.artifacts.entry(run).or_default(), result);
            }
            Event::Log { repo, job, result } => {
                let ra = self.repos.entry(repo).or_default();
                let steps = ra
                    .jobs
                    .values()
                    .filter_map(|l| l.value.as_ref())
                    .flatten()
                    .find(|j| j.id == job)
                    .map(|j| j.steps.clone())
                    .unwrap_or_default();
                ra.logs.insert(
                    job,
                    match result {
                        Ok(text) => LogState::Ready(Box::new(LogView::new(&text, &steps))),
                        Err(e) => LogState::Failed(e),
                    },
                );
            }
            Event::Done { repo, run, result } => {
                let ra = self.repos.entry(repo).or_default();
                ra.busy = None;
                match result {
                    Ok(text) => {
                        ra.runs.at = None;
                        if let Some(run) = run {
                            ra.run_at.remove(&run);
                            if let Some(j) = ra.jobs.get_mut(&run) {
                                j.at = None;
                            }
                        }
                        notes.push((text, true));
                    }
                    Err(e) => notes.push((e, false)),
                }
            }
            Event::Watch { id, result } => self.watch_result(id, result),
        }
    }

    // ------------------------------------------------------------------ loading

    fn load_list(&mut self, info: &RepoInfo) {
        let (Some(slug), Some(token)) = (&info.slug, &info.token) else {
            return;
        };
        let ra = self.repos.entry(info.path.clone()).or_default();
        let want = Filter {
            workflow: ra.workflow,
            branch: ra.this_branch.then(|| info.branch.clone()).flatten(),
        };
        if want != ra.loaded_for {
            ra.loaded_for = want.clone();
            ra.runs = Loadable::default();
        }
        if ra.reload_at.is_some_and(|t| Instant::now() >= t) {
            ra.reload_at = None;
            ra.runs.at = None;
            ra.runs.error = None;
        }
        let active = ra
            .runs
            .value
            .as_ref()
            .is_some_and(|v| v.iter().any(|r| !r.state().done()));
        let ttl = if active { ACTIVE_TTL } else { IDLE_TTL };
        if due(&ra.runs, ttl) {
            ra.runs.loading = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Runs {
                result: github::list_runs(
                    &token,
                    &slug,
                    want.workflow,
                    want.branch.as_deref(),
                    None,
                    50,
                )
                .map_err(err),
                repo,
                filter: want,
            });
        }
        if ra.workflows.value.is_none() && due(&ra.workflows, IDLE_TTL) {
            ra.workflows.loading = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Workflows {
                result: github::list_workflows(&token, &slug).map_err(err),
                repo,
            });
        }
        self.ctx.request_repaint_after(ttl);
        if let Some(t) = ra.reload_at {
            self.ctx
                .request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
    }

    /// The open run: itself (while it runs), its jobs, artifacts and the shown job's log.
    fn load_run(&mut self, info: &RepoInfo, id: u64) {
        let (Some(slug), Some(token)) = (&info.slug, &info.token) else {
            return;
        };
        let ra = self.repos.entry(info.path.clone()).or_default();
        let run_state = ra.known.get(&id).map(|r| r.state());
        let refresh_run = match run_state {
            None => true,
            Some(s) => !s.done() && ra.run_at.get(&id).is_none_or(|t| t.elapsed() > JOBS_TTL),
        };
        if refresh_run && !ra.run_loading.contains(&id) {
            ra.run_loading.insert(id);
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Run {
                result: github::get_run(&token, &slug, id)
                    .map(Box::new)
                    .map_err(err),
                repo,
                id,
            });
        }
        let done = run_state.is_some_and(|s| s.done());
        let jobs = ra.jobs.entry(id).or_default();
        let jobs_active = jobs
            .value
            .as_ref()
            .is_some_and(|v| v.iter().any(|j| !j.state().done()));
        let ttl = if !done || jobs_active {
            JOBS_TTL
        } else {
            Duration::MAX
        };
        if due(jobs, ttl) {
            jobs.loading = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Jobs {
                result: github::run_jobs(&token, &slug, id).map_err(err),
                repo,
                run: id,
            });
        }
        if !done || jobs_active {
            self.ctx.request_repaint_after(JOBS_TTL);
        }
        let arts = ra.artifacts.entry(id).or_default();
        if done && arts.value.is_none() && due(arts, Duration::MAX) {
            arts.loading = true;
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Artifacts {
                result: github::run_artifacts(&token, &slug, id).map_err(err),
                repo,
                run: id,
            });
        }
        // the log of the shown job (and of the failed job ✨ Fix with agent waits for)
        let mut want: Vec<u64> = Vec::new();
        if let Some(list) = ra.jobs.get(&id).and_then(|l| l.value.as_ref()) {
            let shown = ra
                .job
                .get(&id)
                .copied()
                .filter(|j| list.iter().any(|x| x.id == *j))
                .or_else(|| default_job(list));
            if let Some(j) = shown {
                ra.job.insert(id, j);
                want.push(j);
            }
            if let Some((run, j)) = ra.fix {
                if run == id {
                    want.push(j);
                }
            }
            want.retain(|j| {
                list.iter().any(|x| x.id == *j && x.state().done()) && !ra.logs.contains_key(j)
            });
        }
        for job in want {
            ra.logs.insert(job, LogState::Loading);
            let (slug, token, repo) = (slug.clone(), token.clone(), info.path.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Log {
                result: github::job_log(&token, &slug, job).map_err(err),
                repo,
                job,
            });
        }
    }

    /// A background write (re-run, cancel, dispatch, download).
    fn act(
        &mut self,
        info: &RepoInfo,
        run: Option<u64>,
        label: &str,
        f: impl FnOnce(&str, &str) -> Result<String, github::ApiError> + Send + 'static,
    ) {
        let (Some(slug), Some(token)) = (info.slug.clone(), info.token.clone()) else {
            return;
        };
        self.repos.entry(info.path.clone()).or_default().busy = Some(label.to_string());
        let repo = info.path.clone();
        a_spawn(&self.tx, &self.ctx, move || Event::Done {
            repo,
            run,
            result: f(&token, &slug).map_err(err),
        });
    }

    /// Show a run (from a CI check's link).
    pub(super) fn open_run(&mut self, repo: &Path, run: u64, job: Option<u64>) {
        let ra = self.repos.entry(repo.to_path_buf()).or_default();
        ra.selected = Some(run);
        if let Some(j) = job {
            ra.job.insert(run, j);
        }
    }

    // ------------------------------------------------------------------ watching a push

    /// Watch the CI of a pushed commit; `alerts` gets one line when its runs end.
    pub(super) fn watch(
        &mut self,
        repo: PathBuf,
        slug: String,
        token: String,
        branch: String,
        sha: String,
    ) {
        self.watches
            .retain(|w| !(w.repo == repo && w.branch == branch));
        let now = Instant::now();
        self.watches.push(Watch {
            id: self.next_watch,
            repo,
            slug,
            token,
            branch,
            sha,
            since: now,
            // GitHub needs a moment to queue the runs
            next: now + Duration::from_secs(8),
            loading: false,
        });
        self.next_watch += 1;
        self.ctx.request_repaint_after(Duration::from_secs(8));
    }

    pub(super) fn tick(&mut self) {
        let now = Instant::now();
        for w in &mut self.watches {
            if w.loading || now < w.next {
                continue;
            }
            w.loading = true;
            let (id, slug, token, sha) = (w.id, w.slug.clone(), w.token.clone(), w.sha.clone());
            a_spawn(&self.tx, &self.ctx, move || Event::Watch {
                id,
                result: github::list_runs(&token, &slug, None, None, Some(&sha), 30).map_err(err),
            });
        }
        if let Some(next) = self.watches.iter().map(|w| w.next).min() {
            self.ctx.request_repaint_after(
                next.saturating_duration_since(now)
                    .max(Duration::from_secs(1)),
            );
        }
    }

    fn watch_result(&mut self, id: u64, result: Result<Vec<WorkflowRun>, String>) {
        let Some(i) = self.watches.iter().position(|w| w.id == id) else {
            return;
        };
        let w = &mut self.watches[i];
        w.loading = false;
        let age = w.since.elapsed();
        let runs = match result {
            Ok(r) => r,
            Err(_) if age < Duration::from_secs(3 * 3600) => {
                w.next = Instant::now() + Duration::from_secs(60);
                return;
            }
            Err(_) => {
                self.watches.remove(i);
                return;
            }
        };
        // no runs a few minutes after the push: this push has no CI
        if runs.is_empty() {
            if age > Duration::from_secs(240) {
                self.watches.remove(i);
            } else {
                w.next = Instant::now() + Duration::from_secs(15);
            }
            return;
        }
        if runs.iter().any(|r| !r.state().done()) && age < Duration::from_secs(3 * 3600) {
            w.next = Instant::now() + Duration::from_secs(15);
            return;
        }
        let w = self.watches.remove(i);
        let failed: Vec<String> = runs
            .iter()
            .filter(|r| r.state() == RunState::Failure)
            .map(|r| r.name.clone().unwrap_or_else(|| r.display_title.clone()))
            .collect();
        let text = if failed.is_empty() {
            format!("CI passed on {} — {} workflow run(s)", w.branch, runs.len())
        } else {
            format!("CI failed on {}: {}", w.branch, failed.join(", "))
        };
        self.alerts.push((text, failed.is_empty()));
    }

    pub(super) fn take_alerts(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.alerts)
    }

    // ------------------------------------------------------------------ sidebar

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui, info: &RepoInfo) {
        let p = pal(ui);
        self.load_list(info);
        let ra = self.repos.entry(info.path.clone()).or_default();
        ui.horizontal(|ui| {
            let wf_name = ra
                .workflow
                .and_then(|id| {
                    ra.workflows
                        .value
                        .as_ref()?
                        .iter()
                        .find(|w| w.id == id)
                        .map(|w| w.name.clone())
                })
                .unwrap_or_else(|| "All workflows".into());
            egui::ComboBox::from_id_salt("actions_workflow")
                .selected_text(wf_name)
                .width((ui.available_width() - 34.0).max(80.0))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(ra.workflow.is_none(), "All workflows")
                        .clicked()
                    {
                        ra.workflow = None;
                    }
                    for w in ra.workflows.value.iter().flatten() {
                        let label = if w.state == "active" || w.state.is_empty() {
                            RichText::new(&w.name)
                        } else {
                            RichText::new(format!("{} (disabled)", w.name)).color(p.faint)
                        };
                        if ui
                            .selectable_label(ra.workflow == Some(w.id), label)
                            .on_hover_text(&w.path)
                            .clicked()
                        {
                            ra.workflow = Some(w.id);
                        }
                    }
                });
            if ra.runs.loading {
                ui.add(egui::Spinner::new().size(14.0));
            } else if ui
                .small_button("⟳")
                .on_hover_text("Reload from GitHub")
                .clicked()
            {
                ra.runs.at = None;
                ra.runs.error = None;
                ra.workflows = Loadable::default();
                ra.jobs.clear();
                ra.artifacts.clear();
                ra.run_at.clear();
            }
        });
        ui.horizontal(|ui| {
            if ui
                .selectable_label(!ra.this_branch, "All branches")
                .clicked()
            {
                ra.this_branch = false;
            }
            let has_branch = info.branch.is_some();
            let r = ui.add_enabled(
                has_branch,
                egui::Button::selectable(
                    ra.this_branch,
                    info.branch
                        .as_deref()
                        .map(|b| format!("{} {b}", theme::BRANCH))
                        .unwrap_or_else(|| "This branch".into()),
                ),
            );
            if r.on_hover_text("Only runs of the current branch").clicked() {
                ra.this_branch = true;
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut ra.text)
                .hint_text("🔍  Filter runs")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(6.0);
        let w = ui.available_width();
        let run_wf = ui.add(
            egui::Button::new(RichText::new("▶  Run workflow…").strong()).min_size(vec2(w, 30.0)),
        );
        let open_dispatch = run_wf
            .on_hover_text("Start a workflow that has a workflow_dispatch trigger")
            .clicked();
        ui.add_space(6.0);
        let q = ra.text.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("actions_runs")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if let Some(e) = &ra.runs.error {
                    ui.label(RichText::new(e).color(p.red));
                }
                let list = ra.runs.value.as_deref().unwrap_or(&[]);
                if ra.runs.value.is_some() && list.is_empty() {
                    ui.label(
                        RichText::new("No workflow runs yet. Workflows live in .github/workflows.")
                            .color(p.faint),
                    );
                }
                for r in list.iter().filter(|r| run_matches(r, &q)) {
                    let (icon, color) = state_icon(r.state(), p);
                    let mut sub = format!(
                        "{} #{} · {}",
                        r.name.as_deref().unwrap_or("workflow"),
                        r.run_number,
                        r.head_branch.as_deref().unwrap_or(&r.event)
                    );
                    if let Some(a) = &r.actor {
                        sub.push_str(&format!(" · {}", a.login));
                    }
                    sub.push_str(&format!(" · {}", ago(&r.created_at)));
                    if let Some(t) = run_took(r) {
                        sub.push_str(&format!(" · {t}"));
                    }
                    if list_row(
                        ui,
                        icon,
                        color,
                        &r.display_title,
                        &sub,
                        ra.selected == Some(r.id),
                    )
                    .clicked()
                    {
                        ra.selected = Some(r.id);
                    }
                }
            });
        if open_dispatch {
            self.open_dispatch(info);
        }
    }

    // ------------------------------------------------------------------ main area

    pub(super) fn main(&mut self, ui: &mut egui::Ui, info: &RepoInfo) -> Vec<HubAction> {
        let mut out = Vec::new();
        let p = pal(ui);
        let selected = self.repos.get(&info.path).and_then(|r| r.selected);
        let Some(id) = selected else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.2).max(20.0));
                    ui.label(RichText::new("▶").size(40.0).color(p.text_strong));
                    ui.label(
                        RichText::new("GitHub Actions")
                            .size(20.0)
                            .strong()
                            .color(p.text_strong),
                    );
                    ui.label(
                        RichText::new(
                            "Pick a run on the left — jobs, steps and logs, re-run or cancel, \
                             artifacts, or let an agent fix a failure.",
                        )
                        .color(p.subtext),
                    );
                });
            });
            self.dispatch_ui(ui.ctx(), info);
            return out;
        };
        self.load_run(info, id);
        let ra = self.repos.entry(info.path.clone()).or_default();
        let Some(run) = ra.known.get(&id).cloned() else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Spinner::new());
                });
            });
            return out;
        };
        let state = run.state();
        let jobs = ra.jobs.get(&id).and_then(|l| l.value.clone());
        let jobs_error = ra.jobs.get(&id).and_then(|l| l.error.clone());
        let busy = ra.busy.clone();
        let mut todo: Vec<Todo> = Vec::new();

        // ---- header
        egui::Panel::top("actions_header")
            .frame(theme::panel(p.base, 16, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&run.display_title)
                                .size(18.0)
                                .strong()
                                .color(p.text_strong),
                        )
                        .truncate(),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    state_pill(ui, state, p);
                    ui.label(
                        RichText::new(format!(
                            "{} #{}",
                            run.name.as_deref().unwrap_or("workflow"),
                            run.run_number
                        ))
                        .color(p.subtext),
                    );
                    if let Some(n) = run.run_attempt.filter(|n| *n > 1) {
                        ui.label(RichText::new(format!("attempt {n}")).color(p.faint));
                    }
                    if let Some(b) = &run.head_branch {
                        ui.label(
                            RichText::new(format!("{} {b}", theme::BRANCH))
                                .monospace()
                                .color(p.accent_hover),
                        );
                    }
                    let short = &run.head_sha[..run.head_sha.len().min(7)];
                    if ui
                        .link(RichText::new(short).monospace())
                        .on_hover_text("Copy the commit SHA")
                        .clicked()
                    {
                        ui.ctx().copy_text(run.head_sha.clone());
                    }
                    let mut who = run.event.clone();
                    if let Some(a) = &run.actor {
                        who = format!("{who} by {}", a.login);
                    }
                    ui.label(RichText::new(who).color(p.faint));
                    ui.label(RichText::new(ago(&run.created_at)).color(p.faint));
                    if let Some(t) = run_took(&run) {
                        ui.label(RichText::new(format!("⏱ {t}")).color(p.faint));
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if let Some(b) = &busy {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new(format!("{b}…")).color(p.accent_hover));
                        return;
                    }
                    if state == RunState::Failure
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("✨ Fix with agent")
                                        .strong()
                                        .color(p.on_accent),
                                )
                                .fill(p.accent)
                                .stroke(Stroke::NONE)
                                .min_size(vec2(0.0, 28.0)),
                            )
                            .on_hover_text(
                                "Start an agent chat with the failing step and the end of its log",
                            )
                            .clicked()
                    {
                        todo.push(Todo::Fix);
                    }
                    if state.done() {
                        let failed = jobs
                            .as_ref()
                            .is_some_and(|j| j.iter().any(|j| j.state() == RunState::Failure));
                        let r = ui.button("⟲ Re-run ▾");
                        egui::Popup::menu(&r).show(|ui| {
                            if ui
                                .add_enabled(failed, egui::Button::new("Re-run failed jobs"))
                                .clicked()
                            {
                                todo.push(Todo::Rerun(true));
                                ui.close();
                            }
                            if ui.button("Re-run all jobs").clicked() {
                                todo.push(Todo::Rerun(false));
                                ui.close();
                            }
                        });
                    } else if ui.button("■ Cancel run").clicked() {
                        todo.push(Todo::Cancel);
                    }
                    if ui.button("Open on GitHub").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&run.html_url));
                    }
                    ui.label(RichText::new(&run.path).small().color(p.faint));
                });
            });

        // ---- jobs (+ artifacts)
        let ra = self.repos.entry(info.path.clone()).or_default();
        let shown = ra.job.get(&id).copied();
        egui::Panel::left("actions_jobs")
            .resizable(true)
            .default_size(240.0)
            .size_range(180.0..=420.0)
            .frame(theme::panel(p.mantle, 8, 8))
            .show(ui, |ui| {
                ui.label(RichText::new("JOBS").small().color(p.faint));
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("actions_jobs_list")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if let Some(e) = &jobs_error {
                            ui.label(RichText::new(e).color(p.red));
                        }
                        match &jobs {
                            None => {
                                ui.add(egui::Spinner::new());
                            }
                            Some(list) if list.is_empty() => {
                                ui.label(RichText::new("No jobs (yet).").color(p.faint));
                            }
                            Some(list) => {
                                for j in list {
                                    let (icon, color) = state_icon(j.state(), p);
                                    let sub = match j.state() {
                                        RunState::Queued => None,
                                        RunState::Running => took(j.started_at.as_deref(), None),
                                        _ => {
                                            took(j.started_at.as_deref(), j.completed_at.as_deref())
                                        }
                                    }
                                    .unwrap_or_else(|| j.state().label().to_string());
                                    if list_row(ui, icon, color, &j.name, &sub, shown == Some(j.id))
                                        .clicked()
                                    {
                                        ra.job.insert(id, j.id);
                                    }
                                }
                            }
                        }
                        if let Some(arts) = ra.artifacts.get(&id).and_then(|a| a.value.as_ref()) {
                            if !arts.is_empty() {
                                ui.add_space(10.0);
                                ui.label(RichText::new("ARTIFACTS").small().color(p.faint));
                                ui.add_space(2.0);
                                for a in arts {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("📦").color(p.subtext));
                                        ui.add(
                                            egui::Label::new(RichText::new(&a.name).color(p.text))
                                                .truncate(),
                                        )
                                        .on_hover_text(&a.name);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if a.expired {
                                                    ui.label(
                                                        RichText::new("expired")
                                                            .small()
                                                            .color(p.faint),
                                                    );
                                                } else if ui
                                                    .small_button("⬇")
                                                    .on_hover_text(format!(
                                                        "Download {} ({})",
                                                        a.name,
                                                        size(a.size_in_bytes)
                                                    ))
                                                    .clicked()
                                                {
                                                    todo.push(Todo::Download(a.clone()));
                                                }
                                            },
                                        );
                                    });
                                }
                            }
                        }
                    });
            });

        // ---- the shown job: steps + log
        let job = jobs
            .as_ref()
            .and_then(|l| l.iter().find(|j| Some(j.id) == shown).cloned());
        let run_done = state.done();
        egui::CentralPanel::default()
            .frame(theme::panel(p.base, 12, 8))
            .show(ui, |ui| {
                let Some(job) = job else {
                    return;
                };
                let ra = self.repos.entry(info.path.clone()).or_default();
                job_view(ui, ra, &job, run_done, busy.is_none(), &mut todo);
            });

        // ---- run what was clicked
        for t in todo {
            match t {
                Todo::Rerun(failed) => self.act(
                    info,
                    Some(id),
                    if failed {
                        "Re-running failed jobs"
                    } else {
                        "Re-running"
                    },
                    move |tok, slug| {
                        github::rerun_run(tok, slug, id, failed)
                            .map(|_| format!("Re-running run #{}", run.run_number))
                    },
                ),
                Todo::RerunJob(job, name) => {
                    self.act(info, Some(id), "Re-running the job", move |tok, slug| {
                        github::rerun_job(tok, slug, job).map(|_| format!("Re-running “{name}”"))
                    })
                }
                Todo::Cancel => self.act(info, Some(id), "Cancelling", move |tok, slug| {
                    github::cancel_run(tok, slug, id).map(|_| "Cancelling the run".to_string())
                }),
                Todo::Download(a) => {
                    let dest = rfd::FileDialog::new()
                        .set_file_name(format!("{}.zip", a.name))
                        .save_file();
                    if let Some(dest) = dest {
                        self.act(info, None, "Downloading", move |tok, _| {
                            github::download_artifact(tok, &a.archive_download_url, &dest).map(
                                |n| {
                                    format!(
                                        "Saved {} ({})",
                                        dest.file_name()
                                            .map(|f| f.to_string_lossy().to_string())
                                            .unwrap_or_default(),
                                        size(n)
                                    )
                                },
                            )
                        });
                    }
                }
                Todo::Fix => {
                    let ra = self.repos.entry(info.path.clone()).or_default();
                    let failed_job = jobs
                        .as_ref()
                        .and_then(|l| l.iter().find(|j| j.state() == RunState::Failure))
                        .map(|j| j.id);
                    match failed_job {
                        Some(j) => ra.fix = Some((id, j)),
                        None => out.push(fix_action(fix_prompt(&run, None, None, ""), &run, info)),
                    }
                }
            }
        }
        // ✨ Fix with agent: once the failed job's log is here (or couldn't load)
        let ra = self.repos.entry(info.path.clone()).or_default();
        if let Some((run_id, job_id)) = ra.fix {
            let ready = !matches!(ra.logs.get(&job_id), None | Some(LogState::Loading));
            if ready {
                ra.fix = None;
                let job = ra
                    .jobs
                    .get(&run_id)
                    .and_then(|l| l.value.as_ref())
                    .and_then(|l| l.iter().find(|j| j.id == job_id).cloned());
                let step = job.as_ref().and_then(|j| {
                    j.steps
                        .iter()
                        .find(|s| s.state() == RunState::Failure)
                        .cloned()
                });
                let tail = match ra.logs.get(&job_id) {
                    Some(LogState::Ready(v)) => {
                        let si = step.as_ref().and_then(|s| {
                            job.as_ref()?
                                .steps
                                .iter()
                                .position(|x| x.number == s.number)
                        });
                        v.tail(si, 120, 12_000)
                    }
                    _ => String::new(),
                };
                if let Some(r) = ra.known.get(&run_id) {
                    out.push(fix_action(
                        fix_prompt(r, job.as_ref(), step.as_ref(), &tail),
                        r,
                        info,
                    ));
                }
            }
        }
        self.dispatch_ui(ui.ctx(), info);
        out
    }

    // ------------------------------------------------------------------ Run workflow

    fn open_dispatch(&mut self, info: &RepoInfo) {
        let (Some(slug), Some(token)) = (info.slug.clone(), info.token.clone()) else {
            return;
        };
        let ra = self.repos.entry(info.path.clone()).or_default();
        let workflows: Vec<Workflow> = ra
            .workflows
            .value
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|w| w.state == "active" || w.state.is_empty())
            // dynamic workflows (Dependabot, Copilot …) have no file to start by hand
            .filter(|w| w.path.starts_with(".github/workflows/"))
            .collect();
        let remote = info.remote.clone();
        let mut refs: Vec<String> = info
            .remote_branches
            .iter()
            .filter_map(|b| match &remote {
                Some(r) => b.strip_prefix(&format!("{r}/")).map(str::to_string),
                None => Some(b.clone()),
            })
            .filter(|b| b != "HEAD")
            .collect();
        let git_ref = info
            .branch
            .clone()
            .filter(|b| refs.contains(b))
            .or_else(|| {
                ["main", "master", "develop"]
                    .iter()
                    .find(|d| refs.iter().any(|r| r == *d))
                    .map(|d| d.to_string())
            })
            .or_else(|| refs.first().cloned())
            .unwrap_or_else(|| info.branch.clone().unwrap_or_else(|| "main".into()));
        if !refs.contains(&git_ref) {
            refs.insert(0, git_ref.clone());
        }
        let pick = ra
            .workflow
            .and_then(|id| workflows.iter().position(|w| w.id == id))
            .unwrap_or(0);
        self.dispatch = Some(DispatchForm {
            repo: info.path.clone(),
            slug,
            token,
            remote,
            workflows,
            pick,
            git_ref,
            refs,
            inputs: None,
            parsed_for: None,
            values: HashMap::new(),
            sending: false,
            error: None,
        });
    }

    fn dispatch_ui(&mut self, ctx: &egui::Context, info: &RepoInfo) {
        let Some(f) = &mut self.dispatch else {
            return;
        };
        if f.repo != info.path {
            self.dispatch = None;
            return;
        }
        // read the picked workflow's inputs from the file at that branch
        let key = (f.pick, f.git_ref.clone());
        if f.parsed_for.as_ref() != Some(&key) {
            f.parsed_for = Some(key);
            f.inputs = f.workflows.get(f.pick).and_then(|w| {
                read_workflow(&f.repo, f.remote.as_deref(), &f.git_ref, &w.path)
                    .and_then(|y| dispatch_inputs(&y))
            });
            for i in f.inputs.iter().flatten() {
                f.values
                    .entry(i.name.clone())
                    .or_insert_with(|| match i.kind {
                        InputKind::Choice if i.default.is_empty() => {
                            i.options.first().cloned().unwrap_or_default()
                        }
                        InputKind::Bool if i.default.is_empty() => "false".into(),
                        _ => i.default.clone(),
                    });
            }
        }
        let p = theme::palette(ctx.global_style().visuals.dark_mode);
        let mut close = false;
        let mut send = false;
        egui::Modal::new(egui::Id::unique("actions_dispatch")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Run workflow");
            ui.add_space(8.0);
            if f.workflows.is_empty() {
                ui.label(RichText::new("This repository has no active workflows.").color(p.faint));
            } else {
                egui::Grid::new("dispatch_grid")
                    .num_columns(2)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Workflow");
                        egui::ComboBox::from_id_salt("dispatch_wf")
                            .width(300.0)
                            .selected_text(
                                f.workflows
                                    .get(f.pick)
                                    .map(|w| w.name.clone())
                                    .unwrap_or_default(),
                            )
                            .show_ui(ui, |ui| {
                                for (i, w) in f.workflows.iter().enumerate() {
                                    ui.selectable_value(&mut f.pick, i, &w.name)
                                        .on_hover_text(&w.path);
                                }
                            });
                        ui.end_row();
                        ui.label("Use workflow from");
                        egui::ComboBox::from_id_salt("dispatch_ref")
                            .width(300.0)
                            .selected_text(format!("{} {}", theme::BRANCH, f.git_ref))
                            .show_ui(ui, |ui| {
                                for r in &f.refs {
                                    ui.selectable_value(&mut f.git_ref, r.clone(), r);
                                }
                            });
                        ui.end_row();
                        for i in f.inputs.iter().flatten() {
                            let label = if i.required {
                                format!("{} *", i.name)
                            } else {
                                i.name.clone()
                            };
                            let l = ui.label(label);
                            if !i.description.is_empty() {
                                l.on_hover_text(&i.description);
                            }
                            let v = f.values.entry(i.name.clone()).or_default();
                            ui.vertical(|ui| {
                                match i.kind {
                                    InputKind::Bool => {
                                        let mut b = v == "true";
                                        if ui.checkbox(&mut b, "").changed() {
                                            *v = b.to_string();
                                        }
                                    }
                                    InputKind::Choice => {
                                        egui::ComboBox::from_id_salt(("dispatch_in", &i.name))
                                            .width(300.0)
                                            .selected_text(v.clone())
                                            .show_ui(ui, |ui| {
                                                for o in &i.options {
                                                    ui.selectable_value(v, o.clone(), o);
                                                }
                                            });
                                    }
                                    _ => {
                                        ui.add(
                                            egui::TextEdit::singleline(v)
                                                .desired_width(300.0)
                                                .hint_text(match i.kind {
                                                    InputKind::Number => "number",
                                                    InputKind::Environment => "environment",
                                                    _ => "",
                                                }),
                                        );
                                    }
                                }
                                if !i.description.is_empty() {
                                    ui.label(RichText::new(&i.description).small().color(p.faint));
                                }
                            });
                            ui.end_row();
                        }
                    });
                if f.inputs.is_none() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "This workflow can't be started by hand at that branch — its file \
                             needs an `on: workflow_dispatch` trigger.",
                        )
                        .color(p.yellow),
                    );
                }
            }
            if let Some(e) = &f.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(p.red));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if f.sending {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label("Starting…");
                    return;
                }
                if theme::primary_button(ui, "▶ Run workflow", f.inputs.is_some()).clicked() {
                    send = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.dispatch = None;
            return;
        }
        if send {
            let Some(f) = &mut self.dispatch else {
                return;
            };
            match dispatch_values(f.inputs.as_deref().unwrap_or(&[]), &f.values) {
                Err(e) => f.error = Some(e),
                Ok(values) => {
                    let Some(w) = f.workflows.get(f.pick).cloned() else {
                        return;
                    };
                    let (slug, token, git_ref, repo) = (
                        f.slug.clone(),
                        f.token.clone(),
                        f.git_ref.clone(),
                        f.repo.clone(),
                    );
                    self.dispatch = None;
                    let ra = self.repos.entry(repo.clone()).or_default();
                    ra.busy = Some(format!("Starting {}", w.name));
                    ra.reload_at = Some(Instant::now() + Duration::from_secs(4));
                    let name = w.name.clone();
                    a_spawn(&self.tx, &self.ctx, move || Event::Done {
                        repo,
                        run: None,
                        result: github::dispatch_workflow(&token, &slug, w.id, &git_ref, values)
                            .map(|_| {
                                format!(
                                    "Started “{name}” on {git_ref} — it shows up in a few seconds"
                                )
                            })
                            .map_err(err),
                    });
                }
            }
        }
    }
}

#[cfg(debug_assertions)]
impl Actions {
    /// Dev only (`FOXGIT_DEMO=actions[:dispatch|running]`): made-up runs, jobs and a log.
    pub(super) fn demo(&mut self, repo: &Path, arg: &str) {
        let now = chrono::Utc::now();
        let t = |m: i64| (now - chrono::Duration::minutes(m)).to_rfc3339();
        let ts = |m: i64, s: i64| {
            (now - chrono::Duration::minutes(m) + chrono::Duration::seconds(s))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        let run = |id: u64,
                   wf: &str,
                   title: &str,
                   n: u64,
                   branch: &str,
                   status: &str,
                   concl: Option<&str>,
                   who: &str,
                   m: i64,
                   took_s: i64| {
            serde_json::json!({
                "id": id, "name": wf, "display_title": title, "run_number": n, "event": "push",
                "status": status, "conclusion": concl, "head_branch": branch,
                "head_sha": format!("{id:x}abcdef0123456789"), "html_url": "https://github.com/example/web-app/actions/runs/1",
                "created_at": t(m), "updated_at": (now - chrono::Duration::minutes(m) + chrono::Duration::seconds(took_s)).to_rfc3339(),
                "run_started_at": t(m), "actor": {"login": who}, "path": ".github/workflows/ci.yml"
            })
        };
        let runs: Vec<WorkflowRun> = serde_json::from_value(serde_json::json!([
            run(
                906,
                "CI",
                "Show the currency next to prices",
                128,
                "feature/currency",
                "in_progress",
                None,
                "nok",
                1,
                60
            ),
            run(
                905,
                "CI",
                "Dark mode for the checkout page",
                127,
                "feature/dark-checkout",
                "completed",
                Some("failure"),
                "mali",
                14,
                222
            ),
            run(
                904,
                "Deploy preview",
                "Dark mode for the checkout page",
                41,
                "feature/dark-checkout",
                "completed",
                Some("success"),
                "mali",
                15,
                95
            ),
            run(
                903,
                "CI",
                "Bump vite from 5.1 to 5.4",
                126,
                "deps/vite",
                "completed",
                Some("success"),
                "dependabot[bot]",
                180,
                201
            ),
            run(
                902,
                "Release",
                "v1.4.0",
                12,
                "main",
                "completed",
                Some("cancelled"),
                "krit",
                600,
                30
            ),
            run(
                901,
                "CI",
                "Fix rounding of totals",
                125,
                "main",
                "queued",
                None,
                "somchai",
                0,
                0
            ),
        ]))
        .unwrap();
        let workflows: Vec<Workflow> = serde_json::from_value(serde_json::json!([
            {"id": 1, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active"},
            {"id": 2, "name": "Deploy preview", "path": ".github/workflows/preview.yml", "state": "active"},
            {"id": 3, "name": "Release", "path": ".github/workflows/release.yml", "state": "active"},
        ]))
        .unwrap();
        let st = |n: u64, name: &str, c: &str, a: i64, b: i64| serde_json::json!({"name": name, "number": n, "status": "completed", "conclusion": c, "started_at": ts(14, a), "completed_at": ts(14, b)});
        let job = |id: u64, name: &str, c: &str, steps: serde_json::Value| {
            serde_json::json!({"id": id, "name": name, "status": "completed", "conclusion": c,
                "started_at": ts(14, 0), "completed_at": ts(14, 200), "html_url": "https://github.com/example/web-app/actions/runs/1/job/2",
                "runner_name": "GitHub Actions 12", "labels": ["ubuntu-latest"], "steps": steps})
        };
        let test_steps = serde_json::json!([
            st(1, "Set up job", "success", 0, 2),
            st(2, "Checkout", "success", 2, 4),
            st(3, "Install pnpm", "success", 4, 9),
            st(4, "pnpm install", "success", 9, 40),
            st(5, "Lint", "skipped", 40, 40),
            st(6, "Test", "failure", 40, 190),
            st(7, "Post Checkout", "success", 190, 191),
            st(8, "Complete job", "success", 191, 191)
        ]);
        let jobs: Vec<Job> = serde_json::from_value(serde_json::json!([
            job(
                51,
                "build (ubuntu-latest)",
                "success",
                serde_json::json!([
                    st(1, "Set up job", "success", 0, 2),
                    st(2, "Build", "success", 2, 80)
                ])
            ),
            job(52, "test (ubuntu-latest)", "failure", test_steps),
            job(
                53,
                "test (macos-latest)",
                "cancelled",
                serde_json::json!([])
            ),
            job(54, "typecheck", "success", serde_json::json!([])),
        ]))
        .unwrap();
        let mut log = String::new();
        let mut line = |s: i64, text: &str| {
            log.push_str(&format!("{} {text}\n", ts(14, s).replace('Z', ".1234567Z")));
        };
        line(0, "Requested labels: ubuntu-latest");
        line(1, "Current runner version: '2.320.0'");
        line(1, "##[group]Operating System");
        line(1, "Ubuntu 24.04.1 LTS");
        line(1, "##[endgroup]");
        line(2, "##[group]Run actions/checkout@v4");
        line(2, "with:");
        line(2, "  repository: example/web-app");
        line(2, "##[endgroup]");
        line(3, "Syncing repository: example/web-app");
        line(4, "##[group]Run pnpm/action-setup@v4");
        line(4, "##[endgroup]");
        line(9, "##[group]Run pnpm install --frozen-lockfile");
        line(9, "\u{1b}[36;1mpnpm install --frozen-lockfile\u{1b}[0m");
        line(9, "##[endgroup]");
        line(20, "Packages: +412");
        line(39, "Done in 29.1s");
        line(40, "##[group]Run pnpm test");
        line(40, "\u{1b}[36;1mpnpm test\u{1b}[0m");
        line(40, "shell: /usr/bin/bash -e {0}");
        line(40, "##[endgroup]");
        line(41, "> web-app@1.4.0 test /home/runner/work/web-app/web-app");
        line(41, "> vitest run");
        line(
            45,
            " \u{1b}[32m✓\u{1b}[39m src/cart.test.js \u{1b}[2m(12 tests)\u{1b}[22m",
        );
        line(
            46,
            " \u{1b}[31m×\u{1b}[39m src/price.test.js \u{1b}[2m(4 tests | 1 failed)\u{1b}[22m",
        );
        line(46, "   \u{1b}[31m× price > shows the currency\u{1b}[39m");
        line(
            47,
            "\u{1b}[31mAssertionError: expected '12.50' to be '12.50 THB'\u{1b}[39m",
        );
        line(47, " ❯ src/price.test.js:14:33");
        line(48, " Test Files  \u{1b}[1m\u{1b}[31m1 failed\u{1b}[39m\u{1b}[22m | \u{1b}[1m\u{1b}[32m6 passed\u{1b}[39m\u{1b}[22m (7)");
        line(189, "##[warning]Node.js 16 actions are deprecated.");
        line(190, "##[error]Process completed with exit code 1.");
        line(190, "Post job cleanup.");
        line(190, "[command]/usr/bin/git version");
        line(191, "Cleaning up orphan processes");
        let steps = jobs[1].steps.clone();
        let ra = self.repos.entry(repo.to_path_buf()).or_default();
        for r in &runs {
            ra.known.insert(r.id, r.clone());
        }
        ra.runs = Loadable {
            value: Some(runs),
            loading: false,
            error: None,
            at: Some(Instant::now() + Duration::from_secs(3600)),
        };
        ra.workflows = Loadable {
            value: Some(workflows),
            loading: false,
            error: None,
            at: Some(Instant::now()),
        };
        ra.selected = Some(905);
        for id in [905, 906, 904, 903, 902, 901] {
            ra.run_at
                .insert(id, Instant::now() + Duration::from_secs(3600));
        }
        ra.jobs.insert(
            905,
            Loadable {
                value: Some(jobs),
                loading: false,
                error: None,
                at: Some(Instant::now() + Duration::from_secs(3600)),
            },
        );
        ra.artifacts.insert(905, Loadable {
            value: Some(serde_json::from_value(serde_json::json!([
                {"name": "coverage-report", "size_in_bytes": 482_133, "expired": false, "archive_download_url": "https://example.invalid/a"},
                {"name": "playwright-traces", "size_in_bytes": 18_400_000, "expired": false, "archive_download_url": "https://example.invalid/b"}
            ])).unwrap()),
            loading: false, error: None, at: Some(Instant::now()),
        });
        ra.job.insert(905, 52);
        ra.logs
            .insert(52, LogState::Ready(Box::new(LogView::new(&log, &steps))));
        if arg == "running" {
            ra.selected = Some(906);
            let mut j = ra.jobs[&905].value.clone().unwrap();
            for (k, x) in j.iter_mut().enumerate() {
                x.id += 100;
                if k > 0 {
                    x.status = Some(if k == 1 { "in_progress" } else { "queued" }.into());
                    x.conclusion = None;
                    x.completed_at = None;
                }
                for s in &mut x.steps {
                    if s.name == "Test" {
                        s.status = Some("in_progress".into());
                        s.conclusion = None;
                        s.completed_at = None;
                    } else if s.number > 6 || s.name == "Lint" {
                        s.status = Some("queued".into());
                        s.conclusion = None;
                    }
                }
            }
            ra.jobs.insert(
                906,
                Loadable {
                    value: Some(j),
                    loading: false,
                    error: None,
                    at: Some(Instant::now() + Duration::from_secs(3600)),
                },
            );
            ra.job.insert(906, 152);
            ra.artifacts.insert(
                906,
                Loadable {
                    value: Some(Vec::new()),
                    loading: false,
                    error: None,
                    at: Some(Instant::now()),
                },
            );
        }
        if arg == "dispatch" {
            let wfs = ra.workflows.value.clone().unwrap_or_default();
            let inputs = dispatch_inputs(
                "on:\n  workflow_dispatch:\n    inputs:\n      environment:\n        description: Where to deploy\n        type: choice\n        options: [staging, production]\n      version:\n        description: Tag or commit to release\n        required: true\n      dry_run:\n        description: Build only, don't publish\n        type: boolean\n        default: true\n",
            );
            let mut values = HashMap::new();
            values.insert("environment".to_string(), "staging".to_string());
            values.insert("dry_run".to_string(), "true".to_string());
            values.insert("version".to_string(), "v1.5.0".to_string());
            self.dispatch = Some(DispatchForm {
                repo: repo.to_path_buf(),
                slug: "example/web-app".into(),
                token: "demo".into(),
                remote: Some("origin".into()),
                workflows: wfs,
                pick: 2,
                git_ref: "main".into(),
                refs: vec!["main".into(), "feature/currency".into()],
                inputs,
                parsed_for: Some((2, "main".into())),
                values,
                sending: false,
                error: None,
            });
        }
    }
}

enum Todo {
    Rerun(bool),
    RerunJob(u64, String),
    Cancel,
    Download(Artifact),
    Fix,
}

/// Failed job first, then a running one, else the first.
fn default_job(jobs: &[Job]) -> Option<u64> {
    jobs.iter()
        .find(|j| j.state() == RunState::Failure)
        .or_else(|| jobs.iter().find(|j| j.state() == RunState::Running))
        .or_else(|| jobs.first())
        .map(|j| j.id)
}

fn run_matches(r: &WorkflowRun, q: &str) -> bool {
    q.is_empty()
        || r.display_title.to_lowercase().contains(q)
        || r.head_branch
            .as_deref()
            .is_some_and(|b| b.to_lowercase().contains(q))
        || r.name
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(q))
        || r.actor
            .as_ref()
            .is_some_and(|a| a.login.to_lowercase().contains(q))
        || r.head_sha.starts_with(q)
        || r.run_number.to_string() == q.trim_start_matches('#')
}

// ---------------------------------------------------------------------------- job view

fn job_view(
    ui: &mut egui::Ui,
    ra: &mut RepoActions,
    job: &Job,
    run_done: bool,
    idle: bool,
    todo: &mut Vec<Todo>,
) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        let (icon, color) = state_icon(job.state(), p);
        ui.label(RichText::new(icon).color(color).size(15.0));
        ui.add(
            egui::Label::new(
                RichText::new(&job.name)
                    .size(15.0)
                    .strong()
                    .color(p.text_strong),
            )
            .truncate(),
        );
        if let Some(t) = took(job.started_at.as_deref(), job.completed_at.as_deref()) {
            ui.label(RichText::new(t).color(p.faint));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(u) = &job.html_url {
                if ui
                    .small_button("↗")
                    .on_hover_text("Open the job on GitHub")
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                }
            }
            if run_done
                && idle
                && ui
                    .small_button("⟲ Re-run job")
                    .on_hover_text("Re-run only this job")
                    .clicked()
            {
                todo.push(Todo::RerunJob(job.id, job.name.clone()));
            }
            if let Some(LogState::Ready(v)) = ra.logs.get(&job.id) {
                if ui.small_button("⎘ Copy log").clicked() {
                    ui.ctx().copy_text(v.plain(None));
                }
            }
        });
    });
    if let Some(r) = &job.runner_name {
        let mut s = format!("Runner: {r}");
        if !job.labels.is_empty() {
            s.push_str(&format!(" · {}", job.labels.join(", ")));
        }
        ui.label(RichText::new(s).small().color(p.faint));
    }
    ui.add_space(4.0);

    match ra.logs.get_mut(&job.id) {
        Some(LogState::Ready(v)) => {
            find_bar(ui, v);
            ui.add_space(4.0);
            log_rows(ui, v, &job.steps);
        }
        Some(LogState::Loading) => {
            steps_only(ui, &job.steps);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new("Loading the log…").color(p.faint));
            });
        }
        Some(LogState::Failed(e)) => {
            ui.label(RichText::new(format!("Log: {e}")).color(p.faint));
            ui.add_space(4.0);
            steps_only(ui, &job.steps);
        }
        None => {
            steps_only(ui, &job.steps);
            if !job.state().done() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("The log is here when the job ends — live output is on")
                            .color(p.faint),
                    );
                    if let Some(u) = &job.html_url {
                        if ui.link("GitHub").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                        }
                    }
                });
            }
        }
    }
}

/// Steps with their state, no log (running job, or the log isn't available).
fn steps_only(ui: &mut egui::Ui, steps: &[Step]) {
    let p = pal(ui);
    for s in steps {
        ui.horizontal(|ui| {
            let (icon, color) = state_icon(s.state(), p);
            ui.label(RichText::new(icon).color(color));
            ui.label(RichText::new(&s.name).color(p.text));
            if !matches!(s.state(), RunState::Skipped | RunState::Queued) {
                let end = s.completed_at.as_deref().filter(|_| s.state().done());
                if let Some(t) = took(s.started_at.as_deref(), end) {
                    ui.label(RichText::new(t).small().color(p.faint));
                }
            }
        });
    }
}

fn find_bar(ui: &mut egui::Ui, v: &mut LogView) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut v.find)
                .hint_text("🔍  Find in log")
                .desired_width(220.0),
        );
        if r.changed() {
            v.search();
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !v.find.is_empty() {
            ui.label(
                RichText::new(if v.hits.is_empty() {
                    "no match".to_string()
                } else {
                    format!("{}/{}", v.hit + 1, v.hits.len())
                })
                .small()
                .color(p.faint),
            );
            if ui
                .small_button("↑")
                .on_hover_text("Previous match")
                .clicked()
            {
                v.step_hit(false);
            }
            if ui
                .small_button("↓")
                .on_hover_text("Next match (Enter)")
                .clicked()
                || enter
            {
                v.step_hit(true);
                if enter {
                    r.request_focus();
                }
            }
        }
        if let Some(e) = v.first_error() {
            if ui
                .small_button(RichText::new("⚠ First error").color(p.red))
                .clicked()
            {
                v.reveal(e);
            }
        }
        ui.checkbox(&mut v.times, RichText::new("Times").small())
            .on_hover_text("Show the time of every line");
        if ui.small_button("Expand all").clicked() {
            v.open_steps = (0..v.steps.len()).collect();
            v.dirty = true;
        }
        if ui.small_button("Collapse").clicked() {
            v.open_steps.clear();
            v.open_groups.clear();
            v.dirty = true;
        }
    });
}

fn log_rows(ui: &mut egui::Ui, v: &mut LogView, steps: &[Step]) {
    let p = pal(ui);
    if v.dirty {
        v.rows = build_rows(&v.lines, &v.steps, &v.open_steps, &v.open_groups);
        v.dirty = false;
    }
    let font = FontId::monospace(12.0);
    let char_w = ui
        .painter()
        .layout_no_wrap("M".into(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let gutter = 64.0 + if v.times { char_w * 9.0 } else { 0.0 };
    let content_w = gutter + char_w * (v.max_chars as f32 + 4.0);
    let hit_line = v.hits.get(v.hit).copied();
    let hits: HashSet<usize> = if v.find.is_empty() {
        HashSet::new()
    } else {
        v.hits.iter().copied().collect()
    };
    let mut toggle_step: Option<usize> = None;
    let mut toggle_group: Option<usize> = None;
    let mut sa = egui::ScrollArea::both()
        .id_salt("actions_log")
        .auto_shrink(false);
    if let Some(line) = v.scroll_to.take() {
        if let Some(r) = v.rows.iter().position(|r| *r == Row::Line(line)) {
            sa = sa.vertical_scroll_offset((r as f32 * ROW_H - 120.0).max(0.0));
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let rows = &v.rows;
    sa.show_rows(ui, ROW_H, rows.len(), |ui, range| {
        let width = content_w.max(ui.available_width());
        let right = ui.clip_rect().right();
        for ri in range {
            let row = rows[ri];
            let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
            let painter = ui.painter();
            match row {
                Row::Step(si) => {
                    let open = v.open_steps.contains(&si);
                    painter.rect_filled(
                        rect.shrink2(vec2(0.0, 1.0)),
                        4.0,
                        if resp.hovered() { p.hover } else { p.mantle },
                    );
                    theme::paint_caret(
                        painter,
                        pos2(rect.left() + 12.0, rect.center().y),
                        open,
                        p.subtext,
                    );
                    let (name, state, t) = match steps.get(si) {
                        Some(s) => (
                            s.name.as_str(),
                            s.state(),
                            took(s.started_at.as_deref(), s.completed_at.as_deref())
                                .filter(|_| s.state() != RunState::Skipped),
                        ),
                        None => ("Log", RunState::Neutral, None),
                    };
                    let (icon, color) = state_icon(state, p);
                    painter.text(
                        pos2(rect.left() + 28.0, rect.center().y),
                        egui::Align2::CENTER_CENTER,
                        icon,
                        FontId::proportional(12.0),
                        color,
                    );
                    painter.text(
                        pos2(rect.left() + 40.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(13.0),
                        p.text_strong,
                    );
                    if let Some(t) = t {
                        painter.text(
                            pos2(right - 10.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            t,
                            FontId::proportional(11.5),
                            p.faint,
                        );
                    }
                    if resp.clicked() {
                        toggle_step = Some(si);
                    }
                }
                Row::Empty(_) => {
                    painter.text(
                        pos2(rect.left() + gutter, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "(no output)",
                        font.clone(),
                        p.faint,
                    );
                }
                Row::Line(i) => {
                    let l = &v.lines[i];
                    let bg = if Some(i) == hit_line {
                        Some(theme::alpha(p.accent, 0.35))
                    } else if hits.contains(&i) {
                        Some(theme::alpha(p.accent, 0.15))
                    } else {
                        match l.kind {
                            Kind::Error => Some(theme::alpha(p.red, 0.14)),
                            Kind::Warning => Some(theme::alpha(p.yellow, 0.12)),
                            Kind::Notice => Some(theme::alpha(p.blue, 0.10)),
                            _ if resp.hovered() => Some(p.hover),
                            _ => None,
                        }
                    };
                    if let Some(bg) = bg {
                        painter.rect_filled(rect, 0.0, bg);
                    }
                    let num = i - v.steps.get(v.step_of[i]).map_or(0, |r| r.start) + 1;
                    painter.text(
                        pos2(rect.left() + 48.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        num.to_string(),
                        font.clone(),
                        p.faint,
                    );
                    let mut x = rect.left() + 58.0;
                    if v.times {
                        let t =
                            l.ts.and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                                .map(|t| {
                                    t.with_timezone(&chrono::Local)
                                        .format("%H:%M:%S")
                                        .to_string()
                                })
                                .unwrap_or_default();
                        painter.text(
                            pos2(x, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            t,
                            font.clone(),
                            p.faint,
                        );
                        x += char_w * 9.0;
                    }
                    if l.kind == Kind::GroupStart {
                        theme::paint_caret(
                            painter,
                            pos2(x + 4.0, rect.center().y),
                            v.open_groups.contains(&i),
                            p.subtext,
                        );
                        x += 14.0;
                    }
                    let galley = painter.layout_job(line_job(l, &font, p));
                    painter.galley(
                        pos2(x, rect.center().y - galley.size().y / 2.0),
                        galley,
                        p.text,
                    );
                    if resp.clicked() && l.kind == Kind::GroupStart {
                        toggle_group = Some(i);
                    }
                    let si = v.step_of[i];
                    resp.context_menu(|ui| {
                        if ui.button("Copy line").clicked() {
                            ui.ctx().copy_text(l.plain());
                            ui.close();
                        }
                        if ui.button("Copy this step's log").clicked() {
                            ui.ctx().copy_text(v.plain(Some(si)));
                            ui.close();
                        }
                    });
                }
            }
        }
    });
    if let Some(si) = toggle_step {
        if !v.open_steps.remove(&si) {
            v.open_steps.insert(si);
        }
        v.dirty = true;
    }
    if let Some(g) = toggle_group {
        if !v.open_groups.remove(&g) {
            v.open_groups.insert(g);
        }
        v.dirty = true;
    }
}

/// One log line as coloured text (ANSI colours, error / warning / command lines).
fn line_job(l: &LogLine, font: &FontId, p: &theme::Palette) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let base = match l.kind {
        Kind::Error => p.red,
        Kind::Warning => p.yellow,
        Kind::Notice => p.blue,
        Kind::Command => p.teal,
        Kind::Debug => p.faint,
        Kind::GroupStart => p.text_strong,
        _ => p.text,
    };
    let prefix = match l.kind {
        Kind::Error => "Error: ",
        Kind::Warning => "Warning: ",
        Kind::Notice => "Notice: ",
        _ => "",
    };
    if !prefix.is_empty() {
        job.append(prefix, 0.0, egui::TextFormat::simple(font.clone(), base));
    }
    // ANSI segments: each applies from its byte offset to the next one
    let mut bounds: Vec<(usize, Option<u8>, bool)> = vec![(0, None, false)];
    bounds.extend(l.segs.iter().map(|s| (s.start, s.color, s.bold)));
    for (k, (start, color, bold)) in bounds.iter().enumerate() {
        let end = bounds.get(k + 1).map_or(l.text.len(), |b| b.0);
        if *start >= end {
            continue;
        }
        let mut c = color.map_or(base, |c| ansi_color(c, p));
        if *bold && color.is_none() {
            c = p.text_strong;
        }
        job.append(
            &l.text[*start..end],
            0.0,
            egui::TextFormat::simple(font.clone(), c),
        );
    }
    job
}

fn ansi_color(c: u8, p: &theme::Palette) -> Color32 {
    match c % 8 {
        0 => {
            if c >= 8 {
                p.subtext
            } else {
                p.faint
            }
        }
        1 => p.red,
        2 => p.green,
        3 => p.yellow,
        4 => p.blue,
        5 => p.purple,
        6 => p.teal,
        _ => {
            if c >= 8 {
                p.text_strong
            } else {
                p.text
            }
        }
    }
}

pub(super) fn state_icon(s: RunState, p: &theme::Palette) -> (&'static str, Color32) {
    match s {
        RunState::Success => ("✔", p.green),
        RunState::Failure => ("×", p.red),
        RunState::Cancelled => ("⊘", p.faint),
        RunState::Skipped => ("⊘", p.faint),
        RunState::Running => ("●", p.yellow),
        RunState::Queued => ("●", p.faint),
        RunState::Neutral => ("●", p.faint),
    }
}

fn state_pill(ui: &mut egui::Ui, s: RunState, p: &theme::Palette) {
    let color = state_icon(s, p).1;
    let color = if color == p.faint { p.subtext } else { color };
    egui::Frame::new()
        .fill(theme::alpha(color, 0.18))
        .stroke(Stroke::new(1.0, theme::alpha(color, 0.5)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(s.label()).small().strong().color(color))
        });
}

pub(super) fn size(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.0} KB", n as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0),
    }
}

// ---------------------------------------------------------------------------- times

fn secs(ts: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|t| t.timestamp())
}

/// "1m 23s" between two timestamps (until now while there's no end).
fn took(start: Option<&str>, end: Option<&str>) -> Option<String> {
    let s = secs(start?)?;
    let e = match end {
        Some(e) => secs(e)?,
        None => chrono::Utc::now().timestamp(),
    };
    Some(fmt_secs((e - s).max(0)))
}

fn run_took(r: &WorkflowRun) -> Option<String> {
    let start = r.run_started_at.as_deref().unwrap_or(&r.created_at);
    if r.state().done() {
        took(Some(start), Some(&r.updated_at))
    } else if r.state() == RunState::Running {
        took(Some(start), None)
    } else {
        None
    }
}

fn fmt_secs(s: i64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

// ---------------------------------------------------------------------------- the log

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    GroupStart,
    GroupEnd,
    Error,
    Warning,
    Notice,
    Command,
    Debug,
}

/// Colour change at a byte offset of the text (ANSI SGR).
#[derive(Clone, Debug, PartialEq)]
struct Seg {
    start: usize,
    color: Option<u8>,
    bold: bool,
}

#[derive(Clone, Debug)]
struct LogLine {
    ts: Option<i64>,
    kind: Kind,
    text: String,
    segs: Vec<Seg>,
}

impl LogLine {
    fn plain(&self) -> String {
        match self.kind {
            Kind::Error => format!("Error: {}", self.text),
            Kind::Warning => format!("Warning: {}", self.text),
            Kind::Notice => format!("Notice: {}", self.text),
            _ => self.text.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Step(usize),
    Line(usize),
    /// An open step without output.
    Empty(usize),
}

struct LogView {
    lines: Vec<LogLine>,
    /// Lines of each step, in the job's step order (one pseudo-step when unknown).
    steps: Vec<Range<usize>>,
    step_of: Vec<usize>,
    max_chars: usize,
    open_steps: HashSet<usize>,
    open_groups: HashSet<usize>,
    rows: Vec<Row>,
    dirty: bool,
    find: String,
    hits: Vec<usize>,
    hit: usize,
    scroll_to: Option<usize>,
    times: bool,
}

impl LogView {
    fn new(raw: &str, steps: &[Step]) -> Self {
        let lines: Vec<LogLine> = raw.lines().map(parse_line).collect();
        let mut ranges = split_steps(&lines, steps);
        if ranges.is_empty() {
            ranges.push(0..lines.len());
        }
        let mut step_of = vec![0; lines.len()];
        for (s, r) in ranges.iter().enumerate() {
            for i in r.clone() {
                step_of[i] = s;
            }
        }
        // open the failed steps, like github.com (or everything when there are no steps)
        let open_steps: HashSet<usize> = if steps.is_empty() {
            [0].into()
        } else {
            steps
                .iter()
                .enumerate()
                .filter(|(_, s)| s.state() == RunState::Failure)
                .map(|(i, _)| i)
                .collect()
        };
        let max_chars = lines
            .iter()
            .map(|l| l.text.chars().count() + 10)
            .max()
            .unwrap_or(0)
            .min(2000);
        let mut v = LogView {
            lines,
            steps: ranges,
            step_of,
            max_chars,
            open_steps,
            open_groups: HashSet::new(),
            rows: Vec::new(),
            dirty: true,
            find: String::new(),
            hits: Vec::new(),
            hit: 0,
            scroll_to: None,
            times: false,
        };
        if let Some(e) = v.first_error() {
            v.reveal(e);
        }
        v
    }

    fn first_error(&self) -> Option<usize> {
        self.lines.iter().position(|l| l.kind == Kind::Error)
    }

    fn search(&mut self) {
        let q = self.find.to_lowercase();
        self.hits = if q.is_empty() {
            Vec::new()
        } else {
            self.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.kind != Kind::GroupEnd && l.text.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect()
        };
        self.hit = 0;
        if let Some(&i) = self.hits.first() {
            self.reveal(i);
        }
    }

    fn step_hit(&mut self, forward: bool) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.hits.len();
        self.hit = if forward {
            (self.hit + 1) % n
        } else {
            (self.hit + n - 1) % n
        };
        self.reveal(self.hits[self.hit]);
    }

    /// Open the step and group holding line `i` and scroll to it.
    fn reveal(&mut self, i: usize) {
        let s = self.step_of[i];
        self.open_steps.insert(s);
        if let Some(r) = self.steps.get(s) {
            for k in (r.start..=i).rev() {
                match self.lines[k].kind {
                    Kind::GroupEnd if k != i => break,
                    Kind::GroupStart => {
                        if k != i {
                            self.open_groups.insert(k);
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        self.dirty = true;
        self.scroll_to = Some(i);
    }

    /// The text of one step (or all), for the clipboard.
    fn plain(&self, step: Option<usize>) -> String {
        let r = step
            .and_then(|s| self.steps.get(s).cloned())
            .unwrap_or(0..self.lines.len());
        self.lines[r]
            .iter()
            .filter(|l| l.kind != Kind::GroupEnd)
            .map(LogLine::plain)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The last `n` lines of a step (or the whole log), at most `max` bytes.
    fn tail(&self, step: Option<usize>, n: usize, max: usize) -> String {
        let r = step
            .and_then(|s| self.steps.get(s).cloned())
            .filter(|r| !r.is_empty())
            .unwrap_or(0..self.lines.len());
        let lines: Vec<String> = self.lines[r]
            .iter()
            .filter(|l| l.kind != Kind::GroupEnd)
            .map(LogLine::plain)
            .collect();
        let mut text = lines[lines.len().saturating_sub(n)..].join("\n");
        if text.len() > max {
            let mut cut = text.len() - max;
            while !text.is_char_boundary(cut) {
                cut += 1;
            }
            text = format!("…{}", &text[cut..]);
        }
        text
    }
}

fn parse_line(raw: &str) -> LogLine {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let raw = raw.trim_start_matches('\u{feff}');
    let (ts, rest) = split_stamp(raw);
    let (kind, body) = if let Some(b) = rest.strip_prefix("##[group]") {
        (Kind::GroupStart, b)
    } else if rest.starts_with("##[endgroup]") {
        (Kind::GroupEnd, "")
    } else if let Some(b) = rest.strip_prefix("##[error]") {
        (Kind::Error, b)
    } else if let Some(b) = rest.strip_prefix("##[warning]") {
        (Kind::Warning, b)
    } else if let Some(b) = rest.strip_prefix("##[notice]") {
        (Kind::Notice, b)
    } else if let Some(b) = rest.strip_prefix("##[debug]") {
        (Kind::Debug, b)
    } else if let Some(b) = rest
        .strip_prefix("##[command]")
        .or_else(|| rest.strip_prefix("[command]"))
    {
        (Kind::Command, b)
    } else if let Some(b) = rest.strip_prefix("##[section]") {
        (Kind::Text, b)
    } else {
        (Kind::Text, rest)
    };
    let (text, segs) = ansi(body);
    LogLine {
        ts,
        kind,
        text: text.replace('\t', "    "),
        segs,
    }
}

/// `2024-01-10T10:00:04.1234567Z rest` → (seconds, rest).
fn split_stamp(s: &str) -> (Option<i64>, &str) {
    let b = s.as_bytes();
    if b.len() > 20 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' {
        if let Some(sp) = s.find(' ').filter(|sp| *sp <= 40) {
            let stamp = &s[..sp];
            if stamp.ends_with('Z') {
                if let Some(t) = stamp.get(..19).and_then(|t| {
                    chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S").ok()
                }) {
                    return (Some(t.and_utc().timestamp()), &s[sp + 1..]);
                }
            }
        }
    }
    (None, s)
}

/// Strip ANSI escapes, keeping the SGR colours as segments.
fn ansi(s: &str) -> (String, Vec<Seg>) {
    if !s.contains('\x1b') {
        return (s.to_string(), Vec::new());
    }
    let mut out = String::with_capacity(s.len());
    let mut segs = Vec::new();
    let (mut color, mut bold) = (None::<u8>, false);
    let mut rest = s;
    while let Some(i) = rest.find('\x1b') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(r) = rest.strip_prefix('[') else {
            continue;
        };
        let Some(e) = r.find(|c: char| ('@'..='~').contains(&c)) else {
            rest = "";
            break;
        };
        if &r[e..e + 1] == "m" {
            let params: Vec<&str> = r[..e].split(';').collect();
            let mut k = 0;
            while k < params.len() {
                match params[k].parse::<u16>().unwrap_or(0) {
                    0 => {
                        color = None;
                        bold = false;
                    }
                    1 => bold = true,
                    22 => bold = false,
                    n @ 30..=37 => color = Some((n - 30) as u8),
                    n @ 90..=97 => color = Some((n - 90 + 8) as u8),
                    39 => color = None,
                    38 => {
                        // 38;5;n (256 colours: only the first 16 map) or 38;2;r;g;b
                        if params.get(k + 1) == Some(&"5") {
                            color = params
                                .get(k + 2)
                                .and_then(|n| n.parse::<u8>().ok())
                                .filter(|n| *n < 16);
                            k += 2;
                        } else if params.get(k + 1) == Some(&"2") {
                            k += 4;
                        }
                    }
                    _ => {}
                }
                k += 1;
            }
            match segs.last_mut() {
                Some(Seg { start, .. }) if *start == out.len() => {
                    segs.pop();
                }
                _ => {}
            }
            segs.push(Seg {
                start: out.len(),
                color,
                bold,
            });
        }
        rest = &r[e + 1..];
    }
    out.push_str(rest);
    (out, segs)
}

/// The first line of a step in the log: `##[group]Run …`, or the runner's own lines.
fn is_step_start(l: &LogLine) -> bool {
    (l.kind == Kind::GroupStart && l.text.starts_with("Run "))
        || l.text.starts_with("Post job cleanup.")
        || l.text.starts_with("Cleaning up orphan processes")
}

/// Which log lines belong to which step (same order as `steps`). A step starts at its first
/// line at or after its `started_at` (whole seconds); within that second at its first
/// `##[group]Run …` line when there is one (a step often starts in the second the previous
/// one ended). Skipped steps get no lines. Empty when the log has no timestamps.
fn split_steps(lines: &[LogLine], steps: &[Step]) -> Vec<Range<usize>> {
    if steps.is_empty() || lines.iter().all(|l| l.ts.is_none()) {
        return Vec::new();
    }
    let n = lines.len();
    // begin of each step that has output
    let mut begin: Vec<Option<usize>> = vec![None; steps.len()];
    let mut from = 0;
    for (k, s) in steps.iter().enumerate() {
        if s.state() == RunState::Skipped {
            continue;
        }
        if k == 0 || begin.iter().all(Option::is_none) {
            begin[k] = Some(0);
            continue;
        }
        let Some(st) = s.started_at.as_deref().and_then(secs) else {
            continue;
        };
        let mut i = from;
        while i < n && lines[i].ts.is_none_or(|t| t < st) {
            i += 1;
        }
        let mut j = i;
        while j < n && lines[j].ts == Some(st) && !is_step_start(&lines[j]) {
            j += 1;
        }
        if j < n && lines[j].ts == Some(st) {
            i = j;
        }
        begin[k] = Some(i);
        from = i;
    }
    let mut out = vec![0..0; steps.len()];
    let mut next_begin = n;
    for k in (0..steps.len()).rev() {
        match begin[k] {
            Some(b) => {
                out[k] = b..next_begin.max(b);
                next_begin = b;
            }
            None => out[k] = next_begin..next_begin,
        }
    }
    out
}

/// The rows shown: a header per step, then (when open) its lines with closed groups folded.
fn build_rows(
    lines: &[LogLine],
    steps: &[Range<usize>],
    open_steps: &HashSet<usize>,
    open_groups: &HashSet<usize>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for (s, r) in steps.iter().enumerate() {
        rows.push(Row::Step(s));
        if !open_steps.contains(&s) {
            continue;
        }
        if r.is_empty() {
            rows.push(Row::Empty(s));
            continue;
        }
        let mut folded = false;
        for i in r.clone() {
            match lines[i].kind {
                Kind::GroupStart => {
                    rows.push(Row::Line(i));
                    folded = !open_groups.contains(&i);
                }
                Kind::GroupEnd => folded = false,
                _ if folded => {}
                _ => rows.push(Row::Line(i)),
            }
        }
    }
    rows
}

// ---------------------------------------------------------------------------- dispatch

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputKind {
    Text,
    Bool,
    Choice,
    Number,
    Environment,
}

#[derive(Clone, Debug, PartialEq)]
struct Input {
    name: String,
    description: String,
    required: bool,
    kind: InputKind,
    default: String,
    options: Vec<String>,
}

/// The workflow file at a branch: the remote's branch, else the local one, else the file in
/// the working copy (libgit2 reads only).
fn read_workflow(repo: &Path, remote: Option<&str>, git_ref: &str, path: &str) -> Option<String> {
    if let Ok(r) = git2::Repository::open(repo) {
        let mut specs = Vec::new();
        if let Some(rem) = remote {
            specs.push(format!("{rem}/{git_ref}:{path}"));
        }
        specs.push(format!("{git_ref}:{path}"));
        for spec in specs {
            if let Ok(blob) = r.revparse_single(&spec).and_then(|o| o.peel_to_blob()) {
                return Some(String::from_utf8_lossy(blob.content()).into_owned());
            }
        }
    }
    std::fs::read_to_string(repo.join(path)).ok()
}

/// The inputs of a workflow's `workflow_dispatch` trigger; `None` when it has none.
fn dispatch_inputs(yaml: &str) -> Option<Vec<Input>> {
    let docs = YamlLoader::load_from_str(yaml).ok()?;
    let doc = docs.first()?;
    let mut on = &doc["on"];
    if on.is_badvalue() {
        // a YAML 1.1 writer may have turned `on` into `true`
        on = doc.as_hash()?.get(&Yaml::Boolean(true))?;
    }
    match on {
        Yaml::String(s) => (s == "workflow_dispatch").then(Vec::new),
        Yaml::Array(a) => a
            .iter()
            .any(|v| v.as_str() == Some("workflow_dispatch"))
            .then(Vec::new),
        Yaml::Hash(h) => {
            let wd = h.get(&Yaml::String("workflow_dispatch".into()))?;
            let mut out = Vec::new();
            if let Some(inputs) = wd["inputs"].as_hash() {
                for (k, v) in inputs {
                    let Some(name) = k.as_str() else {
                        continue;
                    };
                    let kind = match v["type"].as_str().unwrap_or("string") {
                        "boolean" => InputKind::Bool,
                        "choice" => InputKind::Choice,
                        "number" => InputKind::Number,
                        "environment" => InputKind::Environment,
                        _ => InputKind::Text,
                    };
                    out.push(Input {
                        name: name.to_string(),
                        description: v["description"].as_str().unwrap_or("").to_string(),
                        required: v["required"].as_bool().unwrap_or(false),
                        kind,
                        default: scalar(&v["default"]),
                        options: v["options"]
                            .as_vec()
                            .map(|o| o.iter().map(scalar).collect())
                            .unwrap_or_default(),
                    });
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn scalar(y: &Yaml) -> String {
    match y {
        Yaml::String(s) | Yaml::Real(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => b.to_string(),
        _ => String::new(),
    }
}

/// The inputs to send (all as strings, like github.com), or what's missing.
fn dispatch_values(
    inputs: &[Input],
    values: &HashMap<String, String>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let mut out = serde_json::Map::new();
    for i in inputs {
        let v = values.get(&i.name).map(|s| s.trim()).unwrap_or("");
        if v.is_empty() {
            if i.required && i.kind != InputKind::Bool {
                return Err(format!("“{}” is required", i.name));
            }
            continue;
        }
        if i.kind == InputKind::Number && v.parse::<f64>().is_err() {
            return Err(format!("“{}” must be a number", i.name));
        }
        out.insert(i.name.clone(), serde_json::Value::String(v.to_string()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------- agent

fn fix_prompt(run: &WorkflowRun, job: Option<&Job>, step: Option<&Step>, tail: &str) -> String {
    let mut s = format!(
        "The GitHub Actions run \"{}\" ({} #{}) failed",
        run.display_title,
        run.name.as_deref().unwrap_or("workflow"),
        run.run_number
    );
    if let Some(b) = &run.head_branch {
        s.push_str(&format!(" on branch `{b}`"));
    }
    s.push_str(&format!(
        " (commit {}).\n",
        &run.head_sha[..run.head_sha.len().min(7)]
    ));
    if let Some(j) = job {
        s.push_str(&format!("Failed job: \"{}\"", j.name));
        if let Some(st) = step {
            s.push_str(&format!(", step \"{}\"", st.name));
        }
        s.push_str(".\n");
    }
    if !run.path.is_empty() {
        s.push_str(&format!("Workflow file: {}\n", run.path));
    }
    if !tail.is_empty() {
        s.push_str(&format!(
            "\nEnd of the failing step's log:\n```\n{tail}\n```\n"
        ));
    }
    s.push_str(
        "\nFind the cause and fix it. Run the same check locally if you can, and say what was wrong.",
    );
    s
}

/// The agent works on the run's branch and pushes the fix back onto it when that branch is on
/// our remote; otherwise (a fork's pull request, a tag) on a new branch.
fn fix_action(prompt: String, run: &WorkflowRun, info: &RepoInfo) -> HubAction {
    match (&run.head_branch, &info.remote) {
        (Some(b), Some(r))
            if info
                .remote_branches
                .iter()
                .any(|x| *x == format!("{r}/{b}")) =>
        {
            HubAction::StartAgentOn {
                prompt,
                remote: r.clone(),
                branch: b.clone(),
                pr: None,
            }
        }
        _ => HubAction::StartAgent { prompt },
    }
}

/// `https://github.com/o/r/actions/runs/123/job/456` → (123, Some(456)).
pub fn parse_run_url(url: &str) -> Option<(u64, Option<u64>)> {
    let rest = &url[url.find("/actions/runs/")? + "/actions/runs/".len()..];
    let mut parts = rest.split(['/', '?', '#']);
    let run = parts.next()?.parse().ok()?;
    let job = match (parts.next(), parts.next()) {
        (Some("job"), Some(j)) => j.parse().ok(),
        _ => None,
    };
    Some((run, job))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(n: u64, name: &str, conclusion: &str, start: &str, end: &str) -> Step {
        serde_json::from_value(serde_json::json!({
            "name": name, "number": n, "status": "completed", "conclusion": conclusion,
            "started_at": start, "completed_at": end
        }))
        .unwrap()
    }

    const LOG: &str = "\u{feff}2026-11-29T10:00:01.0000000Z Requested labels: ubuntu-latest
2026-11-29T10:00:02.1000000Z Current runner version: '2.320.0'
2026-11-29T10:00:02.2000000Z ##[group]Operating System
2026-11-29T10:00:02.2000000Z Ubuntu
2026-11-29T10:00:02.3000000Z ##[endgroup]
2026-11-29T10:00:03.1000000Z Complete job name: test
2026-11-29T10:00:03.2000000Z ##[group]Run actions/checkout@v4
2026-11-29T10:00:03.2000000Z with:
2026-11-29T10:00:03.3000000Z ##[endgroup]
2026-11-29T10:00:04.0000000Z Syncing repository: o/r
2026-11-29T10:00:06.0000000Z ##[group]Run cargo test
2026-11-29T10:00:06.0000000Z \u{1b}[36;1mcargo test\u{1b}[0m
2026-11-29T10:00:06.1000000Z ##[endgroup]
2026-11-29T10:00:09.0000000Z test tests::it_works ... \u{1b}[31mFAILED\u{1b}[0m
2026-11-29T10:00:09.5000000Z ##[error]Process completed with exit code 101.
2026-11-29T10:00:10.0000000Z Post job cleanup.
2026-11-29T10:00:10.1000000Z [command]/usr/bin/git version
2026-11-29T10:00:11.0000000Z Cleaning up orphan processes";

    fn steps() -> Vec<Step> {
        vec![
            step(
                1,
                "Set up job",
                "success",
                "2026-11-29T10:00:01Z",
                "2026-11-29T10:00:03Z",
            ),
            step(
                2,
                "Checkout",
                "success",
                "2026-11-29T10:00:03Z",
                "2026-11-29T10:00:05Z",
            ),
            step(
                3,
                "Lint",
                "skipped",
                "2026-11-29T10:00:05Z",
                "2026-11-29T10:00:05Z",
            ),
            step(
                4,
                "Test",
                "failure",
                "2026-11-29T10:00:06Z",
                "2026-11-29T10:00:10Z",
            ),
            step(
                5,
                "Post Checkout",
                "success",
                "2026-11-29T10:00:10Z",
                "2026-11-29T10:00:11Z",
            ),
            step(
                6,
                "Complete job",
                "success",
                "2026-11-29T10:00:11Z",
                "2026-11-29T10:00:11Z",
            ),
        ]
    }

    #[test]
    fn parses_log_lines() {
        let l = parse_line("2026-11-29T10:00:06.0000000Z \u{1b}[36;1mcargo test\u{1b}[0m");
        assert_eq!(l.kind, Kind::Text);
        assert_eq!(l.text, "cargo test");
        assert_eq!(
            l.segs,
            vec![
                Seg {
                    start: 0,
                    color: Some(6),
                    bold: true
                },
                Seg {
                    start: 10,
                    color: None,
                    bold: false
                }
            ]
        );
        assert!(l.ts.is_some());
        let e = parse_line("2026-11-29T10:00:09.5000000Z ##[error]exit code 101");
        assert_eq!((e.kind, e.text.as_str()), (Kind::Error, "exit code 101"));
        assert_eq!(
            parse_line("[command]/usr/bin/git version").kind,
            Kind::Command
        );
        // no timestamp, odd escapes, non-ASCII: kept as text
        let t = parse_line("ราคา \u{1b}[38;5;196mแดง\u{1b}[m\u{1b}]8;;x");
        assert_eq!(t.text, "ราคา แดง]8;;x");
        assert_eq!(t.ts, None);
        assert_eq!(
            split_stamp("2026-11-29T10:00:01Z").0,
            None,
            "no text after the stamp"
        );
    }

    #[test]
    fn splits_the_log_by_step() {
        let lines: Vec<LogLine> = LOG.lines().map(parse_line).collect();
        let r = split_steps(&lines, &steps());
        let text = |k: usize| -> Vec<&str> {
            lines[r[k].clone()]
                .iter()
                .map(|l| l.text.as_str())
                .collect()
        };
        // "Complete job name" is in the second the checkout starts, but before its "Run" line
        assert_eq!(text(0).last(), Some(&"Complete job name: test"));
        assert_eq!(text(1).first(), Some(&"Run actions/checkout@v4"));
        assert!(r[2].is_empty(), "skipped step");
        assert_eq!(text(3).first(), Some(&"Run cargo test"));
        assert_eq!(
            text(3).last(),
            Some(&"Process completed with exit code 101.")
        );
        assert_eq!(text(4), vec!["Post job cleanup.", "/usr/bin/git version"]);
        assert_eq!(text(5), vec!["Cleaning up orphan processes"]);
        assert_eq!(r.last().unwrap().end, lines.len());
        // no timestamps → no split
        let plain: Vec<LogLine> = ["a", "b"].iter().map(|l| parse_line(l)).collect();
        assert!(split_steps(&plain, &steps()).is_empty());
    }

    #[test]
    fn folds_steps_and_groups() {
        let v = LogView::new(LOG, &steps());
        // the failed step is open, its error revealed; the group "Run cargo test" is folded
        assert_eq!(v.open_steps, [3].into());
        let rows = build_rows(&v.lines, &v.steps, &v.open_steps, &v.open_groups);
        let shown: Vec<String> = rows
            .iter()
            .map(|r| match r {
                Row::Step(s) => format!("[{s}]"),
                Row::Line(i) => v.lines[*i].text.clone(),
                Row::Empty(_) => "-".into(),
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                "[0]",
                "[1]",
                "[2]",
                "[3]",
                "Run cargo test",
                "test tests::it_works ... FAILED",
                "Process completed with exit code 101.",
                "[4]",
                "[5]"
            ]
        );
        let mut v = v;
        v.find = "with:".into();
        v.search();
        assert_eq!(v.hits.len(), 1);
        assert!(v.open_steps.contains(&1) && !v.open_groups.is_empty());
        assert!(v
            .tail(Some(3), 2, 1000)
            .ends_with("Error: Process completed with exit code 101."));
        assert!(v.tail(Some(3), 100, 20).starts_with('…'));
    }

    #[test]
    fn reads_dispatch_inputs() {
        let y = r#"
name: Deploy
on:
  push:
    branches: [main]
  workflow_dispatch:
    inputs:
      env:
        description: Where to
        type: choice
        options: [staging, production]
        default: staging
      dry_run:
        type: boolean
        default: true
      count:
        type: number
        required: true
      note:
        description: Free text
"#;
        let i = dispatch_inputs(y).unwrap();
        assert_eq!(i.len(), 4);
        assert_eq!(i[0].kind, InputKind::Choice);
        assert_eq!(i[0].options, vec!["staging", "production"]);
        assert_eq!(i[1].default, "true");
        assert!(i[2].required && i[2].kind == InputKind::Number);
        assert_eq!(i[3].kind, InputKind::Text);
        assert_eq!(dispatch_inputs("on: workflow_dispatch\n"), Some(vec![]));
        assert_eq!(
            dispatch_inputs("on: [push, workflow_dispatch]\n"),
            Some(vec![])
        );
        assert_eq!(
            dispatch_inputs("on:\n  workflow_dispatch:\njobs: {}\n"),
            Some(vec![])
        );
        assert_eq!(dispatch_inputs("on: push\n"), None);
        assert_eq!(dispatch_inputs("not: [valid"), None);

        let mut vals = HashMap::new();
        vals.insert("env".to_string(), "production".to_string());
        assert!(dispatch_values(&i, &vals).unwrap_err().contains("count"));
        vals.insert("count".into(), "x".into());
        assert!(dispatch_values(&i, &vals).unwrap_err().contains("number"));
        vals.insert("count".into(), "3".into());
        let out = dispatch_values(&i, &vals).unwrap();
        assert_eq!(out["count"], "3");
        assert!(!out.contains_key("note"));
    }

    #[test]
    fn run_urls_and_times() {
        assert_eq!(
            parse_run_url("https://github.com/o/r/actions/runs/123/job/456"),
            Some((123, Some(456)))
        );
        assert_eq!(
            parse_run_url("https://github.com/o/r/actions/runs/9?pr=1"),
            Some((9, None))
        );
        assert_eq!(parse_run_url("https://example.com/build/1"), None);
        assert_eq!(fmt_secs(5), "5s");
        assert_eq!(fmt_secs(83), "1m 23s");
        assert_eq!(fmt_secs(7260), "2h 1m");
        assert_eq!(
            took(Some("2026-11-29T10:00:00Z"), Some("2026-11-29T10:01:30Z")).as_deref(),
            Some("1m 30s")
        );
        assert_eq!(size(2048), "2 KB");
    }

    #[test]
    fn fix_prompt_names_the_failure() {
        let run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": 1, "name": "CI", "display_title": "Add prices", "run_number": 42,
            "event": "push", "status": "completed", "conclusion": "failure",
            "head_branch": "feature/x", "head_sha": "abcdef1234567", "html_url": "https://github.com/o/r/actions/runs/1",
            "path": ".github/workflows/ci.yml"
        }))
        .unwrap();
        let st = steps();
        let p = fix_prompt(&run, None, Some(&st[3]), "boom");
        assert!(p.contains("CI #42") && p.contains("`feature/x`") && p.contains("abcdef1"));
        assert!(p.contains("```\nboom\n```"));
        assert_eq!(run.state(), RunState::Failure);
    }
}
