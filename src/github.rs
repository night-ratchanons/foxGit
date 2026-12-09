//! GitHub backend: personal-access-token sign-in, token storage in the OS keychain, listing the
//! repositories the account can access, and handing the token to git for HTTPS remotes on
//! github.com.
//!
//! All functions here block on the network — call them from a background thread.

use serde::Deserialize;
use std::sync::Mutex;
use std::time::Duration;

const API: &str = "https://api.github.com";
// keeps the app's old name (FoxGit), so saved tokens still load after the rename
const KEYCHAIN_SERVICE: &str = "FoxGit GitHub";
/// Where tokens were kept before the app was renamed (moved over on first read).
const LEGACY_KEYCHAIN_SERVICE: &str = "RustTree GitHub";
/// Classic token with the scopes FoxLayers needs pre-ticked: `repo` (private repositories),
/// `read:org` (organization repositories) and `workflow` (pushes that touch .github/workflows).
pub const NEW_TOKEN_URL: &str =
    "https://github.com/settings/tokens/new?scopes=repo,read:org,workflow&description=FoxLayers";
pub const NEW_FINE_GRAINED_TOKEN_URL: &str =
    "https://github.com/settings/personal-access-tokens/new";

#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub login: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub html_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GhRepo {
    pub full_name: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub fork: bool,
    #[serde(default)]
    pub archived: bool,
    pub clone_url: String,
    pub ssh_url: String,
    pub html_url: String,
}

#[derive(Debug)]
pub enum ApiError {
    /// The token was rejected (expired or revoked).
    Auth(String),
    Other(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Auth(m) | ApiError::Other(m) => f.write_str(m),
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .user_agent("FoxLayers")
        .build()
        .into()
}

fn net(e: ureq::Error) -> ApiError {
    ApiError::Other(format!("Network error: {e}"))
}

fn api_get(token: &str, path: &str) -> Result<String, ApiError> {
    api(token, path, None)
}

/// GET (`body` = None) or POST a JSON body to the GitHub REST API.
fn api(token: &str, path: &str, body: Option<serde_json::Value>) -> Result<String, ApiError> {
    api_method(
        token,
        if body.is_some() { "POST" } else { "GET" },
        path,
        body,
    )
}

/// Any REST call (GET / POST / PUT / PATCH / DELETE) with an optional JSON body.
fn api_method(
    token: &str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<String, ApiError> {
    let url = if path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{API}{path}")
    };
    let auth = format!("Bearer {token}");
    let a = agent();
    macro_rules! send {
        ($req:expr) => {{
            let req = $req
                .header("Authorization", &auth)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
            match body {
                Some(json) => req.send_json(json),
                None => req.send_empty(),
            }
        }};
    }
    let res = match method {
        "POST" => send!(a.post(&url)),
        "PUT" => send!(a.put(&url)),
        "PATCH" => send!(a.patch(&url)),
        "DELETE" => a
            .delete(&url)
            .header("Authorization", &auth)
            .header("Accept", "application/vnd.github+json")
            .call(),
        _ => a
            .get(&url)
            .header("Authorization", &auth)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call(),
    };
    let mut r = res.map_err(net)?;
    let status = r.status().as_u16();
    let body = r
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| ApiError::Other(e.to_string()))?;
    if (200..300).contains(&status) {
        return Ok(body);
    }
    Err(match status {
        401 => ApiError::Auth(
            "GitHub rejected the token (401) — it may have expired or been revoked".into(),
        ),
        _ => ApiError::Other(format!("GitHub: {} (HTTP {status})", error_message(&body))),
    })
}

fn json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, ApiError> {
    serde_json::from_str(body)
        .map_err(|e| ApiError::Other(format!("Unexpected answer from GitHub: {e}")))
}

// ---------------------------------------------------------------------------
// Pull requests, issues, checks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct Who {
    pub login: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PullRef {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Label {
    pub name: String,
    #[serde(default)]
    pub color: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    pub user: Who,
    pub html_url: String,
    pub head: PullRef,
    pub base: PullRef,
    #[serde(default)]
    pub merged: Option<bool>,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub mergeable: Option<bool>,
    #[serde(default)]
    pub mergeable_state: Option<String>,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub changed_files: Option<u64>,
    #[serde(default)]
    pub labels: Vec<Label>,
}

impl Pull {
    pub fn is_merged(&self) -> bool {
        self.merged == Some(true) || self.merged_at.is_some()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct PullFile {
    pub filename: String,
    pub status: String,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub patch: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Comment {
    pub user: Who,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Review {
    pub user: Who,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub submitted_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    pub user: Who,
    pub html_url: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub comments: u64,
    #[serde(default)]
    pub pull_request: Option<serde_json::Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Success,
    Failure,
    Neutral,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    pub url: Option<String>,
}

pub fn list_pulls(token: &str, slug: &str, state: &str) -> Result<Vec<Pull>, ApiError> {
    json(&api_get(
        token,
        &format!("/repos/{slug}/pulls?state={state}&per_page=60&sort=updated&direction=desc"),
    )?)
}

pub fn get_pull(token: &str, slug: &str, n: u64) -> Result<Pull, ApiError> {
    json(&api_get(token, &format!("/repos/{slug}/pulls/{n}"))?)
}

pub fn pull_files(token: &str, slug: &str, n: u64) -> Result<Vec<PullFile>, ApiError> {
    let mut all: Vec<PullFile> = Vec::new();
    for page in 1..=5 {
        let batch: Vec<PullFile> = json(&api_get(
            token,
            &format!("/repos/{slug}/pulls/{n}/files?per_page=100&page={page}"),
        )?)?;
        let len = batch.len();
        all.extend(batch);
        if len < 100 {
            break;
        }
    }
    Ok(all)
}

pub fn issue_comments(token: &str, slug: &str, n: u64) -> Result<Vec<Comment>, ApiError> {
    json(&api_get(
        token,
        &format!("/repos/{slug}/issues/{n}/comments?per_page=100"),
    )?)
}

pub fn pull_reviews(token: &str, slug: &str, n: u64) -> Result<Vec<Review>, ApiError> {
    json(&api_get(
        token,
        &format!("/repos/{slug}/pulls/{n}/reviews?per_page=100"),
    )?)
}

/// GitHub Actions check runs and classic commit statuses for one commit, as one list.
pub fn checks(token: &str, slug: &str, sha: &str) -> Result<Vec<Check>, ApiError> {
    #[derive(Deserialize)]
    struct Run {
        name: String,
        status: String,
        #[serde(default)]
        conclusion: Option<String>,
        #[serde(default)]
        html_url: Option<String>,
    }
    #[derive(Deserialize)]
    struct Runs {
        check_runs: Vec<Run>,
    }
    #[derive(Deserialize)]
    struct Ctx {
        context: String,
        state: String,
        #[serde(default)]
        target_url: Option<String>,
    }
    #[derive(Deserialize)]
    struct Combined {
        statuses: Vec<Ctx>,
    }
    let runs: Runs = json(&api_get(
        token,
        &format!("/repos/{slug}/commits/{sha}/check-runs?per_page=100"),
    )?)?;
    let mut out: Vec<Check> = runs
        .check_runs
        .into_iter()
        .map(|r| Check {
            state: match (r.status.as_str(), r.conclusion.as_deref()) {
                ("completed", Some("success")) => CheckState::Success,
                (
                    "completed",
                    Some(
                        "failure" | "timed_out" | "cancelled" | "action_required"
                        | "startup_failure",
                    ),
                ) => CheckState::Failure,
                ("completed", _) => CheckState::Neutral,
                _ => CheckState::Pending,
            },
            name: r.name,
            url: r.html_url,
        })
        .collect();
    if let Ok(body) = api_get(token, &format!("/repos/{slug}/commits/{sha}/status")) {
        if let Ok(c) = serde_json::from_str::<Combined>(&body) {
            out.extend(c.statuses.into_iter().map(|s| Check {
                state: match s.state.as_str() {
                    "success" => CheckState::Success,
                    "failure" | "error" => CheckState::Failure,
                    _ => CheckState::Pending,
                },
                name: s.context,
                url: s.target_url,
            }));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// GitHub Actions
// ---------------------------------------------------------------------------

/// One workflow run.
#[derive(Clone, Debug, Deserialize)]
pub struct WorkflowRun {
    pub id: u64,
    /// The workflow's name.
    #[serde(default)]
    pub name: Option<String>,
    /// What GitHub shows as the run's title (commit subject, PR title …).
    #[serde(default)]
    pub display_title: String,
    pub run_number: u64,
    #[serde(default)]
    pub run_attempt: Option<u64>,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub head_branch: Option<String>,
    pub head_sha: String,
    pub html_url: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub run_started_at: Option<String>,
    #[serde(default)]
    pub actor: Option<Who>,
    /// `.github/workflows/ci.yml`
    #[serde(default)]
    pub path: String,
}

impl WorkflowRun {
    pub fn state(&self) -> RunState {
        RunState::of(self.status.as_deref(), self.conclusion.as_deref())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub runner_name: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
}

impl Job {
    pub fn state(&self) -> RunState {
        RunState::of(self.status.as_deref(), self.conclusion.as_deref())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Step {
    pub name: String,
    pub number: u64,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
}

impl Step {
    pub fn state(&self) -> RunState {
        RunState::of(self.status.as_deref(), self.conclusion.as_deref())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Workflow {
    pub id: u64,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Artifact {
    pub name: String,
    #[serde(default)]
    pub size_in_bytes: u64,
    #[serde(default)]
    pub expired: bool,
    pub archive_download_url: String,
}

/// Where a run / job / step is, from GitHub's `status` + `conclusion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Queued,
    Running,
    Success,
    Failure,
    Cancelled,
    Skipped,
    Neutral,
}

impl RunState {
    pub fn of(status: Option<&str>, conclusion: Option<&str>) -> Self {
        match (status.unwrap_or(""), conclusion) {
            ("completed", Some("success")) => RunState::Success,
            (
                "completed",
                Some("failure" | "timed_out" | "startup_failure" | "action_required"),
            ) => RunState::Failure,
            ("completed", Some("cancelled")) => RunState::Cancelled,
            ("completed", Some("skipped")) => RunState::Skipped,
            ("completed", _) => RunState::Neutral,
            ("in_progress", _) => RunState::Running,
            // queued, waiting, requested, pending
            _ => RunState::Queued,
        }
    }

    pub fn done(self) -> bool {
        !matches!(self, RunState::Queued | RunState::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            RunState::Queued => "Queued",
            RunState::Running => "In progress",
            RunState::Success => "Success",
            RunState::Failure => "Failed",
            RunState::Cancelled => "Cancelled",
            RunState::Skipped => "Skipped",
            RunState::Neutral => "Neutral",
        }
    }
}

/// Percent-encode a query-string value (branch names may hold `#`, `+`, `&` …).
pub fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Workflow runs, newest first: of one workflow and/or branch / commit when given.
pub fn list_runs(
    token: &str,
    slug: &str,
    workflow: Option<u64>,
    branch: Option<&str>,
    head_sha: Option<&str>,
    per_page: u32,
) -> Result<Vec<WorkflowRun>, ApiError> {
    #[derive(Deserialize)]
    struct R {
        workflow_runs: Vec<WorkflowRun>,
    }
    let mut path = match workflow {
        Some(id) => format!("/repos/{slug}/actions/workflows/{id}/runs?per_page={per_page}"),
        None => format!("/repos/{slug}/actions/runs?per_page={per_page}"),
    };
    if let Some(b) = branch {
        path.push_str(&format!("&branch={}", query_escape(b)));
    }
    if let Some(s) = head_sha {
        path.push_str(&format!("&head_sha={}", query_escape(s)));
    }
    json::<R>(&api_get(token, &path)?).map(|r| r.workflow_runs)
}

pub fn get_run(token: &str, slug: &str, id: u64) -> Result<WorkflowRun, ApiError> {
    json(&api_get(
        token,
        &format!("/repos/{slug}/actions/runs/{id}"),
    )?)
}

pub fn list_workflows(token: &str, slug: &str) -> Result<Vec<Workflow>, ApiError> {
    #[derive(Deserialize)]
    struct R {
        workflows: Vec<Workflow>,
    }
    json::<R>(&api_get(
        token,
        &format!("/repos/{slug}/actions/workflows?per_page=100"),
    )?)
    .map(|r| r.workflows)
}

/// The jobs of a run's latest attempt.
pub fn run_jobs(token: &str, slug: &str, id: u64) -> Result<Vec<Job>, ApiError> {
    #[derive(Deserialize)]
    struct R {
        jobs: Vec<Job>,
    }
    let mut all = Vec::new();
    for page in 1..=5 {
        let batch = json::<R>(&api_get(
            token,
            &format!("/repos/{slug}/actions/runs/{id}/jobs?per_page=100&page={page}"),
        )?)?
        .jobs;
        let len = batch.len();
        all.extend(batch);
        if len < 100 {
            break;
        }
    }
    Ok(all)
}

pub fn run_artifacts(token: &str, slug: &str, id: u64) -> Result<Vec<Artifact>, ApiError> {
    #[derive(Deserialize)]
    struct R {
        artifacts: Vec<Artifact>,
    }
    json::<R>(&api_get(
        token,
        &format!("/repos/{slug}/actions/runs/{id}/artifacts?per_page=100"),
    )?)
    .map(|r| r.artifacts)
}

/// GET with the token, following GitHub's redirect to the file (job logs, artifacts). ureq
/// doesn't send the Authorization header on to the storage host.
fn get_file(
    token: &str,
    url: &str,
    timeout: Duration,
    accept: &str,
) -> Result<ureq::http::Response<ureq::Body>, ApiError> {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .user_agent("FoxLayers")
        .build()
        .into();
    let mut r = a
        .get(url)
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(net)?;
    let status = r.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(r);
    }
    let body = r
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .unwrap_or_default();
    Err(match status {
        401 => ApiError::Auth(
            "GitHub rejected the token (401) — it may have expired or been revoked".into(),
        ),
        404 => ApiError::Other("Not available (yet) on GitHub (HTTP 404)".into()),
        410 => ApiError::Other("GitHub no longer keeps it — it expired (HTTP 410)".into()),
        _ => ApiError::Other(format!("GitHub: {} (HTTP {status})", error_message(&body))),
    })
}

/// The plain-text log of a finished job.
pub fn job_log(token: &str, slug: &str, job_id: u64) -> Result<String, ApiError> {
    let mut r = get_file(
        token,
        &format!("{API}/repos/{slug}/actions/jobs/{job_id}/logs"),
        Duration::from_secs(120),
        JSON_ACCEPT,
    )?;
    let bytes = r
        .body_mut()
        .with_config()
        .limit(128 << 20)
        .read_to_vec()
        .map_err(|e| ApiError::Other(format!("Network error: {e}")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Save an artifact's zip to `dest`; returns the size.
pub fn download_artifact(token: &str, url: &str, dest: &std::path::Path) -> Result<u64, ApiError> {
    save_file(token, url, dest, JSON_ACCEPT)
}

const JSON_ACCEPT: &str = "application/vnd.github+json";

fn save_file(
    token: &str,
    url: &str,
    dest: &std::path::Path,
    accept: &str,
) -> Result<u64, ApiError> {
    let mut r = get_file(token, url, Duration::from_secs(3600), accept)?;
    let part = dest.with_extension("part");
    let io = |e: std::io::Error| ApiError::Other(format!("Could not save the file: {e}"));
    let mut f = std::fs::File::create(&part).map_err(io)?;
    let n = std::io::copy(&mut r.body_mut().as_reader(), &mut f).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        io(e)
    })?;
    drop(f);
    std::fs::rename(&part, dest).map_err(io)?;
    Ok(n)
}

/// Re-run every job of a run, or only the failed ones.
pub fn rerun_run(token: &str, slug: &str, id: u64, failed_only: bool) -> Result<(), ApiError> {
    let what = if failed_only {
        "rerun-failed-jobs"
    } else {
        "rerun"
    };
    api_method(
        token,
        "POST",
        &format!("/repos/{slug}/actions/runs/{id}/{what}"),
        None,
    )
    .map(|_| ())
}

pub fn rerun_job(token: &str, slug: &str, job_id: u64) -> Result<(), ApiError> {
    api_method(
        token,
        "POST",
        &format!("/repos/{slug}/actions/jobs/{job_id}/rerun"),
        None,
    )
    .map(|_| ())
}

pub fn cancel_run(token: &str, slug: &str, id: u64) -> Result<(), ApiError> {
    api_method(
        token,
        "POST",
        &format!("/repos/{slug}/actions/runs/{id}/cancel"),
        None,
    )
    .map(|_| ())
}

/// Start a `workflow_dispatch` workflow on a branch / tag with its inputs.
pub fn dispatch_workflow(
    token: &str,
    slug: &str,
    workflow_id: u64,
    git_ref: &str,
    inputs: serde_json::Map<String, serde_json::Value>,
) -> Result<(), ApiError> {
    api_method(
        token,
        "POST",
        &format!("/repos/{slug}/actions/workflows/{workflow_id}/dispatches"),
        Some(serde_json::json!({ "ref": git_ref, "inputs": inputs })),
    )
    .map(|_| ())
}

// ---------------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub id: u64,
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub published_at: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub upload_url: String,
    #[serde(default)]
    pub target_commitish: String,
    #[serde(default)]
    pub author: Option<Who>,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    /// The name shown: the title, else the tag.
    pub fn title(&self) -> &str {
        self.name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(&self.tag_name)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReleaseAsset {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub download_count: u64,
    /// API URL (works for private repositories with `Accept: application/octet-stream`).
    pub url: String,
    #[serde(default)]
    pub browser_download_url: String,
}

/// What a new / edited release says.
#[derive(Clone, Debug, Default)]
pub struct ReleaseDraft {
    pub tag_name: String,
    pub target_commitish: String,
    pub name: String,
    pub body: String,
    pub draft: bool,
    pub prerelease: bool,
    pub make_latest: bool,
}

impl ReleaseDraft {
    fn json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "tag_name": self.tag_name,
            "name": self.name,
            "body": self.body,
            "draft": self.draft,
            "prerelease": self.prerelease,
            "make_latest": if self.make_latest && !self.prerelease { "true" } else { "false" },
        });
        if !self.target_commitish.is_empty() {
            v["target_commitish"] = self.target_commitish.clone().into();
        }
        v
    }
}

pub fn list_releases(token: &str, slug: &str) -> Result<Vec<Release>, ApiError> {
    json(&api_get(
        token,
        &format!("/repos/{slug}/releases?per_page=50"),
    )?)
}

/// Creates the tag at `target_commitish` too when it doesn't exist yet.
pub fn create_release(token: &str, slug: &str, d: &ReleaseDraft) -> Result<Release, ApiError> {
    json(&api(
        token,
        &format!("/repos/{slug}/releases"),
        Some(d.json()),
    )?)
}

pub fn update_release(
    token: &str,
    slug: &str,
    id: u64,
    d: &ReleaseDraft,
) -> Result<Release, ApiError> {
    json(&api_method(
        token,
        "PATCH",
        &format!("/repos/{slug}/releases/{id}"),
        Some(d.json()),
    )?)
}

/// Deletes the release only; its tag stays.
pub fn delete_release(token: &str, slug: &str, id: u64) -> Result<(), ApiError> {
    api_method(
        token,
        "DELETE",
        &format!("/repos/{slug}/releases/{id}"),
        None,
    )
    .map(|_| ())
}

pub fn delete_release_asset(token: &str, slug: &str, id: u64) -> Result<(), ApiError> {
    api_method(
        token,
        "DELETE",
        &format!("/repos/{slug}/releases/assets/{id}"),
        None,
    )
    .map(|_| ())
}

/// GitHub's generated release notes (merged pull requests, new contributors, full changelog
/// link) → (title, body).
pub fn generate_notes(
    token: &str,
    slug: &str,
    tag: &str,
    target: &str,
    previous: Option<&str>,
) -> Result<(String, String), ApiError> {
    #[derive(Deserialize)]
    struct Notes {
        name: String,
        body: String,
    }
    let mut req = serde_json::json!({ "tag_name": tag });
    if !target.is_empty() {
        req["target_commitish"] = target.into();
    }
    if let Some(p) = previous.filter(|p| !p.is_empty()) {
        req["previous_tag_name"] = p.into();
    }
    let n: Notes = json(&api(
        token,
        &format!("/repos/{slug}/releases/generate-notes"),
        Some(req),
    )?)?;
    Ok((n.name, n.body))
}

/// Save a release asset (API URL, so private repositories work too); returns the size.
pub fn download_release_asset(
    token: &str,
    url: &str,
    dest: &std::path::Path,
) -> Result<u64, ApiError> {
    save_file(token, url, dest, "application/octet-stream")
}

/// The upload URL of a release (`…/assets{?name,label}`) for a file name.
pub fn asset_upload_url(upload_url: &str, name: &str) -> String {
    let base = upload_url.split('{').next().unwrap_or(upload_url);
    format!("{base}?name={}", query_escape(name))
}

/// Attach a file to a release.
pub fn upload_release_asset(
    token: &str,
    upload_url: &str,
    file: &std::path::Path,
) -> Result<ReleaseAsset, ApiError> {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| ApiError::Other("Not a file".into()))?;
    let bytes =
        std::fs::read(file).map_err(|e| ApiError::Other(format!("Could not read {name}: {e}")))?;
    let a: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3600)))
        .http_status_as_error(false)
        .user_agent("FoxLayers")
        .build()
        .into();
    let mut r = a
        .post(&asset_upload_url(upload_url, &name))
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", JSON_ACCEPT)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Content-Type", "application/octet-stream")
        .send(&bytes[..])
        .map_err(net)?;
    let status = r.status().as_u16();
    let body = r
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .unwrap_or_default();
    if (200..300).contains(&status) {
        return json(&body);
    }
    Err(match status {
        401 => ApiError::Auth(
            "GitHub rejected the token (401) — it may have expired or been revoked".into(),
        ),
        422 => ApiError::Other(format!("{name}: a file with that name is already attached")),
        _ => ApiError::Other(format!("GitHub: {} (HTTP {status})", error_message(&body))),
    })
}

pub fn create_pull(
    token: &str,
    slug: &str,
    title: &str,
    body: &str,
    head: &str,
    base: &str,
    draft: bool,
) -> Result<Pull, ApiError> {
    json(&api(
        token,
        &format!("/repos/{slug}/pulls"),
        Some(
            serde_json::json!({"title": title, "body": body, "head": head, "base": base, "draft": draft}),
        ),
    )?)
}

/// method: "merge" | "squash" | "rebase"
/// Pull requests matching a query string (`state=closed&head=owner:branch` …).
pub fn pulls_where(token: &str, slug: &str, query: &str) -> Result<Vec<Pull>, ApiError> {
    json(&api_get(token, &format!("/repos/{slug}/pulls?{query}"))?)
}

/// Point a pull request at another base branch.
pub fn set_base(token: &str, slug: &str, n: u64, base: &str) -> Result<(), ApiError> {
    api_method(
        token,
        "PATCH",
        &format!("/repos/{slug}/pulls/{n}"),
        Some(serde_json::json!({ "base": base })),
    )
    .map(|_| ())
}

pub fn merge_pull(token: &str, slug: &str, n: u64, method: &str) -> Result<(), ApiError> {
    api_method(
        token,
        "PUT",
        &format!("/repos/{slug}/pulls/{n}/merge"),
        Some(serde_json::json!({"merge_method": method})),
    )
    .map(|_| ())
}

pub fn add_comment(token: &str, slug: &str, n: u64, body: &str) -> Result<(), ApiError> {
    api(
        token,
        &format!("/repos/{slug}/issues/{n}/comments"),
        Some(serde_json::json!({"body": body})),
    )
    .map(|_| ())
}

/// event: "APPROVE" | "REQUEST_CHANGES" | "COMMENT"
pub fn submit_review(
    token: &str,
    slug: &str,
    n: u64,
    event: &str,
    body: &str,
) -> Result<(), ApiError> {
    api(
        token,
        &format!("/repos/{slug}/pulls/{n}/reviews"),
        Some(serde_json::json!({"event": event, "body": body})),
    )
    .map(|_| ())
}

/// Close or reopen an issue or pull request ("closed" / "open").
pub fn set_state(token: &str, slug: &str, n: u64, state: &str) -> Result<(), ApiError> {
    api_method(
        token,
        "PATCH",
        &format!("/repos/{slug}/issues/{n}"),
        Some(serde_json::json!({"state": state})),
    )
    .map(|_| ())
}

/// Open issues (GitHub lists pull requests as issues too; those are dropped).
/// What a new pull request can be given, besides title and body.
#[derive(Clone, Debug, Default)]
pub struct PrMeta {
    /// People who can be assigned / asked for review.
    pub people: Vec<String>,
    pub labels: Vec<Label>,
    /// (number, title)
    pub milestones: Vec<(u64, String)>,
    /// Open issues (number, title), to link with "Closes #n".
    pub issues: Vec<(u64, String)>,
}

/// Assignable users, labels and open milestones of a repository (each part best effort).
pub fn pr_meta(token: &str, slug: &str) -> Result<PrMeta, ApiError> {
    #[derive(Deserialize)]
    struct Ms {
        number: u64,
        title: String,
    }
    let people: Vec<Who> = json(&api_get(
        token,
        &format!("/repos/{slug}/assignees?per_page=100"),
    )?)?;
    let labels: Vec<Label> = api_get(token, &format!("/repos/{slug}/labels?per_page=100"))
        .and_then(|b| json(&b))
        .unwrap_or_default();
    let milestones: Vec<Ms> = api_get(
        token,
        &format!("/repos/{slug}/milestones?state=open&per_page=50"),
    )
    .and_then(|b| json(&b))
    .unwrap_or_default();
    let issues = list_issues(token, slug, "open").unwrap_or_default();
    Ok(PrMeta {
        people: people.into_iter().map(|w| w.login).collect(),
        labels,
        milestones: milestones
            .into_iter()
            .map(|m| (m.number, m.title))
            .collect(),
        issues: issues.into_iter().map(|i| (i.number, i.title)).collect(),
    })
}

/// Ask people to review pull request `n`.
pub fn request_reviewers(
    token: &str,
    slug: &str,
    n: u64,
    reviewers: &[String],
) -> Result<(), ApiError> {
    api(
        token,
        &format!("/repos/{slug}/pulls/{n}/requested_reviewers"),
        Some(serde_json::json!({ "reviewers": reviewers })),
    )
    .map(|_| ())
}

/// Assignees, labels and milestone of an issue / pull request.
pub fn set_issue_meta(
    token: &str,
    slug: &str,
    n: u64,
    assignees: &[String],
    labels: &[String],
    milestone: Option<u64>,
) -> Result<(), ApiError> {
    let mut body = serde_json::json!({ "assignees": assignees, "labels": labels });
    if let Some(m) = milestone {
        body["milestone"] = serde_json::json!(m);
    }
    api_method(
        token,
        "PATCH",
        &format!("/repos/{slug}/issues/{n}"),
        Some(body),
    )
    .map(|_| ())
}

pub fn list_issues(token: &str, slug: &str, state: &str) -> Result<Vec<Issue>, ApiError> {
    let all: Vec<Issue> = json(&api_get(
        token,
        &format!("/repos/{slug}/issues?state={state}&per_page=60&sort=updated&direction=desc"),
    )?)?;
    Ok(all
        .into_iter()
        .filter(|i| i.pull_request.is_none())
        .collect())
}

pub fn get_issue(token: &str, slug: &str, n: u64) -> Result<Issue, ApiError> {
    json(&api_get(token, &format!("/repos/{slug}/issues/{n}"))?)
}

/// The repository's default branch (for a new pull request's base).
pub fn default_branch(token: &str, slug: &str) -> Result<String, ApiError> {
    #[derive(Deserialize)]
    struct R {
        default_branch: String,
    }
    json::<R>(&api_get(token, &format!("/repos/{slug}"))?).map(|r| r.default_branch)
}

// ---------------------------------------------------------------------------
// Pull request review threads (inline comments)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadComment {
    /// REST id (replies go to it).
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created: String,
}

/// An inline review conversation on one line of a pull request's diff.
#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    /// GraphQL node id (resolve / unresolve).
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub path: String,
    /// Line in the current diff (None when outdated).
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    /// "RIGHT" (new side) or "LEFT" (old side).
    pub side: String,
    pub comments: Vec<ThreadComment>,
}

const THREADS_QUERY: &str = r#"
query($owner: String!, $name: String!, $n: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $n) {
      reviewThreads(first: 100) {
        nodes {
          id isResolved isOutdated path line originalLine diffSide
          comments(first: 50) { nodes { databaseId body createdAt author { login } } }
        }
      }
    }
  }
}
"#;

pub fn parse_threads(data: &serde_json::Value) -> Vec<Thread> {
    let nodes = &data["repository"]["pullRequest"]["reviewThreads"]["nodes"];
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some(Thread {
                id: t["id"].as_str()?.to_string(),
                resolved: t["isResolved"].as_bool().unwrap_or(false),
                outdated: t["isOutdated"].as_bool().unwrap_or(false),
                path: t["path"].as_str()?.to_string(),
                line: t["line"].as_u64(),
                original_line: t["originalLine"].as_u64(),
                side: t["diffSide"].as_str().unwrap_or("RIGHT").to_string(),
                comments: t["comments"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| ThreadComment {
                        id: c["databaseId"].as_u64().unwrap_or(0),
                        author: c["author"]["login"].as_str().unwrap_or("ghost").to_string(),
                        body: c["body"].as_str().unwrap_or("").to_string(),
                        created: c["createdAt"].as_str().unwrap_or("").to_string(),
                    })
                    .collect(),
            })
        })
        .collect()
}

pub fn review_threads(token: &str, slug: &str, n: u64) -> Result<Vec<Thread>, ApiError> {
    let (owner, name) = slug
        .split_once('/')
        .ok_or_else(|| ApiError::Other(format!("Not a repository: {slug}")))?;
    let data = graphql(
        token,
        THREADS_QUERY,
        serde_json::json!({ "owner": owner, "name": name, "n": n }),
    )?;
    Ok(parse_threads(&data))
}

/// A new inline comment on one line of the diff (`side` "RIGHT" = the new file).
#[allow(clippy::too_many_arguments)]
pub fn add_review_comment(
    token: &str,
    slug: &str,
    n: u64,
    commit_id: &str,
    path: &str,
    line: u64,
    side: &str,
    body: &str,
) -> Result<(), ApiError> {
    api(
        token,
        &format!("/repos/{slug}/pulls/{n}/comments"),
        Some(serde_json::json!({
            "body": body, "commit_id": commit_id, "path": path, "line": line, "side": side
        })),
    )
    .map(|_| ())
}

pub fn reply_review_comment(
    token: &str,
    slug: &str,
    n: u64,
    comment_id: u64,
    body: &str,
) -> Result<(), ApiError> {
    api(
        token,
        &format!("/repos/{slug}/pulls/{n}/comments/{comment_id}/replies"),
        Some(serde_json::json!({ "body": body })),
    )
    .map(|_| ())
}

pub fn resolve_thread(token: &str, thread_id: &str, resolve: bool) -> Result<(), ApiError> {
    let m = if resolve {
        "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) { thread { id } } }"
    } else {
        "mutation($id: ID!) { unresolveReviewThread(input: {threadId: $id}) { thread { id } } }"
    };
    graphql(token, m, serde_json::json!({ "id": thread_id })).map(|_| ())
}

/// An open pull request and the files it changes (conflict radar).
#[derive(Clone, Debug, PartialEq)]
pub struct PrFiles {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head: String,
    pub files: Vec<String>,
}

const PR_FILES_QUERY: &str = r#"
query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    pullRequests(states: OPEN, first: 40, orderBy: {field: UPDATED_AT, direction: DESC}) {
      nodes { number title headRefName author { login } files(first: 100) { nodes { path } } }
    }
  }
}
"#;

pub fn parse_pr_files(data: &serde_json::Value) -> Vec<PrFiles> {
    data["repository"]["pullRequests"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            Some(PrFiles {
                number: n["number"].as_u64()?,
                title: n["title"].as_str().unwrap_or("").to_string(),
                author: n["author"]["login"].as_str().unwrap_or("ghost").to_string(),
                head: n["headRefName"].as_str().unwrap_or("").to_string(),
                files: n["files"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f["path"].as_str().map(String::from))
                    .collect(),
            })
        })
        .collect()
}

/// Open pull requests of a repository with their changed files (one GraphQL request).
pub fn open_pr_files(token: &str, slug: &str) -> Result<Vec<PrFiles>, ApiError> {
    let (owner, name) = slug
        .split_once('/')
        .ok_or_else(|| ApiError::Other(format!("Not a repository: {slug}")))?;
    let data = graphql(
        token,
        PR_FILES_QUERY,
        serde_json::json!({ "owner": owner, "name": name }),
    )?;
    Ok(parse_pr_files(&data))
}

/// A GraphQL query; returns `data` (GraphQL errors without data are an error).
pub fn graphql(
    token: &str,
    query: &str,
    variables: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let body = api(
        token,
        "/graphql",
        Some(serde_json::json!({ "query": query, "variables": variables })),
    )?;
    let mut v: serde_json::Value = json(&body)?;
    let data = v["data"].take();
    if data.is_null() {
        let msg = v["errors"][0]["message"]
            .as_str()
            .unwrap_or("GraphQL request failed")
            .to_string();
        return Err(ApiError::Other(format!("GitHub: {msg}")));
    }
    Ok(data)
}

/// The human part of a GitHub error response, e.g. "name already exists on this account".
fn error_message(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.chars().take(200).collect();
    };
    let detail: Vec<&str> = v["errors"]
        .as_array()
        .map(|errs| errs.iter().filter_map(|e| e["message"].as_str()).collect())
        .unwrap_or_default();
    let msg = v["message"].as_str().unwrap_or("request failed");
    if detail.is_empty() {
        msg.to_string()
    } else {
        format!("{msg}: {}", detail.join("; "))
    }
}

/// Organizations the account belongs to (where it may be able to create repositories).
pub fn list_orgs(token: &str) -> Result<Vec<String>, ApiError> {
    #[derive(Deserialize)]
    struct Org {
        login: String,
    }
    let body = api_get(token, "/user/orgs?per_page=100")?;
    let orgs: Vec<Org> = serde_json::from_str(&body).map_err(|e| ApiError::Other(e.to_string()))?;
    Ok(orgs.into_iter().map(|o| o.login).collect())
}

/// Create an empty repository for the user (`org` = None) or in an organization.
pub fn create_repo(
    token: &str,
    org: Option<&str>,
    name: &str,
    description: &str,
    private: bool,
) -> Result<GhRepo, ApiError> {
    let path = match org {
        Some(o) => format!("/orgs/{o}/repos"),
        None => "/user/repos".to_string(),
    };
    let body = api(
        token,
        &path,
        Some(serde_json::json!({
            "name": name,
            "description": description,
            "private": private,
            "auto_init": false,
        })),
    )?;
    serde_json::from_str(&body).map_err(|e| ApiError::Other(e.to_string()))
}

/// A repository name GitHub accepts: letters, digits, `-`, `_` and `.` (other characters become `-`).
pub fn sanitize_repo_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches('-').to_string()
}

/// The account a token belongs to.
pub fn fetch_user(token: &str) -> Result<User, ApiError> {
    let body = api_get(token, "/user")?;
    serde_json::from_str(&body).map_err(|e| ApiError::Other(e.to_string()))
}

/// Every repository the account can access: its own, ones it collaborates on, and those of
/// organizations it belongs to.
pub fn list_repos(token: &str) -> Result<Vec<GhRepo>, ApiError> {
    let mut all: Vec<GhRepo> = Vec::new();
    for page in 1..=50 {
        let body = api_get(
            token,
            &format!(
                "/user/repos?per_page=100&page={page}&sort=full_name\
                 &affiliation=owner,collaborator,organization_member"
            ),
        )?;
        let batch: Vec<GhRepo> =
            serde_json::from_str(&body).map_err(|e| ApiError::Other(e.to_string()))?;
        let n = batch.len();
        all.extend(batch);
        if n < 100 {
            break;
        }
    }
    all.sort_by_key(|r| r.full_name.to_lowercase());
    all.dedup_by(|a, b| a.full_name == b.full_name);
    Ok(all)
}

// ---------------------------------------------------------------------------
// Keychain
// ---------------------------------------------------------------------------

pub fn save_token(login: &str, token: &str) -> Result<(), String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, login)
        .and_then(|e| e.set_password(token))
        .map_err(|e| e.to_string())
}

pub fn load_token(login: &str) -> Result<String, String> {
    let current = keyring::Entry::new(KEYCHAIN_SERVICE, login).and_then(|e| e.get_password());
    match current {
        Ok(t) => Ok(t),
        Err(err) => {
            // Signed in before the rename? Move the token to the new keychain entry.
            let legacy = keyring::Entry::new(LEGACY_KEYCHAIN_SERVICE, login)
                .and_then(|e| e.get_password().map(|t| (e, t)));
            match legacy {
                Ok((old, t)) => {
                    if save_token(login, &t).is_ok() {
                        let _ = old.delete_credential();
                    }
                    Ok(t)
                }
                Err(_) => Err(err.to_string()),
            }
        }
    }
}

pub fn delete_token(login: &str) {
    if let Ok(e) = keyring::Entry::new(KEYCHAIN_SERVICE, login) {
        let _ = e.delete_credential();
    }
}

// ---------------------------------------------------------------------------
// Credentials for git
// ---------------------------------------------------------------------------

static GIT_CREDENTIALS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Accounts (login, token) git may use for HTTPS remotes on github.com — the active account
/// first. An empty list stops FoxLayers from answering for github.com.
pub fn set_git_credentials(accounts: Vec<(String, String)>) {
    if let Ok(mut c) = GIT_CREDENTIALS.lock() {
        *c = accounts;
    }
}

/// `git -c …` arguments and environment variables for a git child process.
pub type GitCredential = (Vec<String>, Vec<(String, String)>);

/// Picks the account by the user name in the remote URL (`https://alice@github.com/…`, which
/// FoxLayers writes when it clones or creates a repository for an account); a URL without a user
/// name gets the active account (index 0). An unknown user name gets no answer, so git asks.
const HELPER: &str = r#"!f() { test "$1" = get || exit 0; u=; while IFS= read -r l; do [ -z "$l" ] && break; case "$l" in username=*) u=${l#username=};; esac; done; i=0; while :; do eval "n=\${FOXGIT_GH_USER_$i-}"; [ -z "$n" ] && break; if [ -z "$u" ] || [ "$n" = "$u" ]; then eval "t=\$FOXGIT_GH_TOKEN_$i"; echo "username=$n"; echo "password=$t"; exit 0; fi; i=$((i+1)); done; }; f"#;

/// Extra `git -c …` arguments and environment for a git child process.
///
/// The empty `helper=` resets the helper list for github.com only (so a stale entry in
/// osxkeychain / Credential Manager can't win), then a tiny inline helper answers with a
/// token from the environment. Other hosts keep the user's own helpers.
pub fn git_credential() -> Option<GitCredential> {
    let c = GIT_CREDENTIALS.lock().ok()?;
    if c.is_empty() {
        return None;
    }
    let mut env = Vec::new();
    for (i, (user, token)) in c.iter().enumerate() {
        env.push((format!("FOXGIT_GH_USER_{i}"), user.clone()));
        env.push((format!("FOXGIT_GH_TOKEN_{i}"), token.clone()));
    }
    Some((
        vec![
            "-c".into(),
            "credential.https://github.com.helper=".into(),
            "-c".into(),
            format!("credential.https://github.com.helper={HELPER}"),
        ],
        env,
    ))
}

/// The user name in an HTTPS URL (`https://alice@github.com/…` → `alice`).
pub fn url_user(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let (auth, _) = rest.split_once('@')?;
    let host_start = rest.find('/').unwrap_or(rest.len());
    (auth.len() < host_start && !auth.is_empty()).then(|| auth.split(':').next().unwrap_or(auth))
}

/// The same HTTPS URL with `user` (or no user) in it; other URLs (SSH) are returned unchanged.
pub fn url_with_user(url: &str, user: Option<&str>) -> String {
    let Some(rest) = url.strip_prefix("https://") else {
        return url.to_string();
    };
    let rest = match url_user(url) {
        Some(_) => rest.split_once('@').map(|(_, r)| r).unwrap_or(rest),
        None => rest,
    };
    match user {
        Some(u) => format!("https://{u}@{rest}"),
        None => format!("https://{rest}"),
    }
}

/// `owner/name` (lower-case) for a github.com remote URL in any of its usual forms.
pub fn repo_slug(url: &str) -> Option<String> {
    let lower = url.trim().to_lowercase();
    let at = lower.find("github.com")?;
    let rest = lower[at + "github.com".len()..].trim_start_matches([':', '/']);
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {

    /// Parses real GitHub responses into our types (public data, no token; ~8 requests).
    /// `cargo test gh_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn gh_live_responses_parse() {
        let get = |path: &str| -> String {
            let mut res = agent()
                .get(format!("{API}{path}"))
                .header("Accept", "application/vnd.github+json")
                .call()
                .unwrap();
            assert!(res.status().is_success(), "{path}: {}", res.status());
            res.body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_string()
                .unwrap()
        };
        let slug = "cli/cli";
        let pulls: Vec<Pull> =
            serde_json::from_str(&get(&format!("/repos/{slug}/pulls?state=open&per_page=5")))
                .unwrap();
        assert!(!pulls.is_empty());
        let n = pulls[0].number;
        let pr: Pull = serde_json::from_str(&get(&format!("/repos/{slug}/pulls/{n}"))).unwrap();
        println!(
            "#{} {} +{:?} -{:?} mergeable={:?} {:?}",
            pr.number, pr.title, pr.additions, pr.deletions, pr.mergeable, pr.mergeable_state
        );
        let files: Vec<PullFile> =
            serde_json::from_str(&get(&format!("/repos/{slug}/pulls/{n}/files?per_page=5")))
                .unwrap();
        println!(
            "{} file(s), first: {:?}",
            files.len(),
            files.first().map(|f| &f.filename)
        );
        let _: Vec<Comment> = serde_json::from_str(&get(&format!(
            "/repos/{slug}/issues/{n}/comments?per_page=5"
        )))
        .unwrap();
        let _: Vec<Review> =
            serde_json::from_str(&get(&format!("/repos/{slug}/pulls/{n}/reviews?per_page=5")))
                .unwrap();
        let issues: Vec<Issue> =
            serde_json::from_str(&get(&format!("/repos/{slug}/issues?state=open&per_page=5")))
                .unwrap();
        println!(
            "{} issue(s)/PRs, {} real issues",
            issues.len(),
            issues.iter().filter(|i| i.pull_request.is_none()).count()
        );
        let runs: serde_json::Value = serde_json::from_str(&get(&format!(
            "/repos/{slug}/commits/{}/check-runs?per_page=5",
            pr.head.sha
        )))
        .unwrap();
        println!("check runs: {}", runs["total_count"]);

        // GitHub Actions: runs → jobs (+ steps) → artifacts, workflows
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<WorkflowRun>,
        }
        let runs: Runs = serde_json::from_str(&get(&format!(
            "/repos/{slug}/actions/runs?per_page=5&status=completed"
        )))
        .unwrap();
        let run = &runs.workflow_runs[0];
        println!(
            "run {} {:?} #{} {:?} {}",
            run.id,
            run.name,
            run.run_number,
            run.state(),
            run.display_title
        );
        #[derive(Deserialize)]
        struct Jobs {
            jobs: Vec<Job>,
        }
        let jobs: Jobs =
            serde_json::from_str(&get(&format!("/repos/{slug}/actions/runs/{}/jobs", run.id)))
                .unwrap();
        let job = &jobs.jobs[0];
        println!(
            "job {} {:?}, {} step(s), first {:?}",
            job.name,
            job.state(),
            job.steps.len(),
            job.steps.first().map(|s| (&s.name, s.state()))
        );
        #[derive(Deserialize)]
        struct Arts {
            artifacts: Vec<Artifact>,
        }
        let arts: Arts = serde_json::from_str(&get(&format!(
            "/repos/{slug}/actions/runs/{}/artifacts",
            run.id
        )))
        .unwrap();
        println!("{} artifact(s)", arts.artifacts.len());
        #[derive(Deserialize)]
        struct Wfs {
            workflows: Vec<Workflow>,
        }
        let wfs: Wfs =
            serde_json::from_str(&get(&format!("/repos/{slug}/actions/workflows"))).unwrap();
        println!(
            "{} workflow(s), first {:?}",
            wfs.workflows.len(),
            wfs.workflows.first().map(|w| &w.path)
        );
    }

    use super::*;

    #[test]
    fn repo_names_and_errors() {
        assert_eq!(sanitize_repo_name(" my app (v2) "), "my-app--v2");
        assert_eq!(sanitize_repo_name("foxgit"), "foxgit");
        assert_eq!(
            error_message(
                r#"{"message":"Repository creation failed.","errors":[{"message":"name already exists on this account"}]}"#
            ),
            "Repository creation failed.: name already exists on this account"
        );
        assert_eq!(error_message(r#"{"message":"Not Found"}"#), "Not Found");
    }

    #[test]
    fn slugs() {
        for u in [
            "https://github.com/Owner/Repo.git",
            "https://github.com/owner/repo",
            "https://user@github.com/owner/repo.git/",
            "git@github.com:owner/repo.git",
            "ssh://git@github.com/owner/repo",
        ] {
            assert_eq!(repo_slug(u).as_deref(), Some("owner/repo"), "{u}");
        }
        assert_eq!(repo_slug("https://gitlab.com/owner/repo"), None);
        assert_eq!(repo_slug("https://github.com/owner"), None);
    }

    #[test]
    fn url_users() {
        assert_eq!(url_user("https://alice@github.com/o/r.git"), Some("alice"));
        assert_eq!(url_user("https://github.com/o/r.git"), None);
        assert_eq!(url_user("git@github.com:o/r.git"), None);
        assert_eq!(
            url_with_user("https://github.com/o/r.git", Some("bob")),
            "https://bob@github.com/o/r.git"
        );
        assert_eq!(
            url_with_user("https://alice@github.com/o/r.git", Some("bob")),
            "https://bob@github.com/o/r.git"
        );
        assert_eq!(
            url_with_user("https://alice@github.com/o/r.git", None),
            "https://github.com/o/r.git"
        );
        assert_eq!(
            url_with_user("git@github.com:o/r.git", Some("bob")),
            "git@github.com:o/r.git"
        );
    }

    #[test]
    fn git_picks_the_account_by_url_user() {
        set_git_credentials(vec![
            ("octo".into(), "tok-active".into()),
            ("night-cat".into(), "tok-second".into()),
        ]);
        let (args, env) = git_credential().unwrap();
        set_git_credentials(Vec::new());
        let dir = tempfile::tempdir().unwrap();
        let fill = |desc: &str| {
            let out = std::process::Command::new("git")
                .current_dir(dir.path())
                .args(&args)
                .args([
                    "-c",
                    "credential.helper=!f() { echo username=other; echo password=otherpw; }; f",
                ])
                .args(["credential", "fill"])
                .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .env("GIT_TERMINAL_PROMPT", "0")
                // keep the user's own helpers (osxkeychain …) out of the test
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut c| {
                    use std::io::Write;
                    c.stdin
                        .take()
                        .unwrap()
                        .write_all(format!("{desc}\n\n").as_bytes())?;
                    c.wait_with_output()
                })
                .unwrap();
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        // no user in the URL → the active account
        let a = fill("protocol=https\nhost=github.com");
        assert!(
            a.contains("username=octo") && a.contains("password=tok-active"),
            "{a}"
        );
        // user in the URL → that account's token
        let b = fill("protocol=https\nhost=github.com\nusername=night-cat");
        assert!(b.contains("password=tok-second"), "{b}");
        // a user we don't know → we stay quiet and the next helper answers
        let c = fill("protocol=https\nhost=github.com\nusername=stranger");
        assert!(c.contains("password=otherpw") && !c.contains("tok-"), "{c}");
        // other hosts are never answered by us
        let d = fill("protocol=https\nhost=git.example.invalid");
        assert!(d.contains("password=otherpw") && !d.contains("tok-"), "{d}");
        assert!(git_credential().is_none());
    }
}
