//! Linear issues: personal API key in the OS keychain (like the GitHub token), validated with
//! the `viewer` query; Projects → Inbox → Linear lists the issues assigned to you or those of
//! your teams' active cycles, filtered by state, with the description and comments and
//! "✨ Ask an agent" (an agent chat whose branch is the issue's own `branchName`), Copy branch
//! name, Open in Linear. `ABC-123` keys of your teams are linked in History's commit details.
//!
//! API: POST https://api.linear.app/graphql with `Authorization: <key>` (no "Bearer" for
//! personal keys). All network on threads, results over a channel (`Linear::poll`, like hub.rs).
//! Parsing is unit-tested with sample answers; `cargo test linear_live -- --ignored` with
//! `LINEAR_API_KEY` set checks the real API.

use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, RichText};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::RwLock;
use std::time::{Duration, Instant};

const API: &str = "https://api.linear.app/graphql";
// keeps the app's old name (FoxGit), so saved tokens still load after the rename
const KEYCHAIN_SERVICE: &str = "FoxGit Linear";
const KEYCHAIN_USER: &str = "api-key";
pub const KEY_URL: &str = "https://linear.app/settings/account/security";

// ---------------------------------------------------------------------------
// Data + parsing (pure)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Viewer {
    pub name: String,
    pub email: String,
    pub org: String,
    /// Workspace URL key: https://linear.app/<url_key>/issue/ABC-1
    pub url_key: String,
    /// Keys of the viewer's teams ("ENG", "WEB" …).
    pub teams: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Issue {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub branch: String,
    pub state: String,
    /// triage / backlog / unstarted / started / completed / canceled
    pub state_type: String,
    pub state_color: String,
    pub priority: u8,
    pub priority_label: String,
    pub team: String,
    pub assignee: String,
    pub cycle: Option<u32>,
    pub updated: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Detail {
    pub issue: Issue,
    pub description: String,
    pub comments: Vec<Comment>,
}

fn s(v: &Value, path: &str) -> String {
    v.pointer(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `data` of a GraphQL answer, or the first error's message.
pub fn data(body: &Value) -> Result<&Value, String> {
    if let Some(e) = body
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        let msg = e
            .pointer("/extensions/userPresentableMessage")
            .or_else(|| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(format!("Linear: {msg}"));
    }
    body.get("data")
        .filter(|d| !d.is_null())
        .ok_or_else(|| "Linear sent no data".to_string())
}

pub fn parse_viewer(body: &Value) -> Result<Viewer, String> {
    let v = data(body)?.get("viewer").ok_or("Linear sent no viewer")?;
    let name = match s(v, "/displayName") {
        n if n.is_empty() => s(v, "/name"),
        n => n,
    };
    Ok(Viewer {
        name,
        email: s(v, "/email"),
        org: s(v, "/organization/name"),
        url_key: s(v, "/organization/urlKey"),
        teams: v
            .pointer("/teams/nodes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|t| s(t, "/key"))
                    .filter(|k| !k.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn parse_issue(v: &Value) -> Issue {
    Issue {
        id: s(v, "/id"),
        identifier: s(v, "/identifier"),
        title: s(v, "/title"),
        url: s(v, "/url"),
        branch: s(v, "/branchName"),
        state: s(v, "/state/name"),
        state_type: s(v, "/state/type"),
        state_color: s(v, "/state/color"),
        priority: v.get("priority").and_then(Value::as_f64).unwrap_or(0.0) as u8,
        priority_label: s(v, "/priorityLabel"),
        team: s(v, "/team/key"),
        assignee: match s(v, "/assignee/displayName") {
            n if n.is_empty() => s(v, "/assignee/name"),
            n => n,
        },
        cycle: v
            .pointer("/cycle/number")
            .and_then(Value::as_f64)
            .map(|n| n as u32),
        updated: s(v, "/updatedAt"),
    }
}

pub fn parse_issues(body: &Value) -> Result<Vec<Issue>, String> {
    Ok(data(body)?
        .pointer("/issues/nodes")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(parse_issue).collect())
        .unwrap_or_default())
}

pub fn parse_detail(body: &Value) -> Result<Detail, String> {
    let v = data(body)?.get("issue").ok_or("Linear sent no issue")?;
    Ok(Detail {
        issue: parse_issue(v),
        description: s(v, "/description"),
        comments: v
            .pointer("/comments/nodes")
            .and_then(Value::as_array)
            .map(|a| {
                let mut c: Vec<Comment> = a
                    .iter()
                    .map(|c| Comment {
                        author: match s(c, "/user/displayName") {
                            n if n.is_empty() => match s(c, "/user/name") {
                                n if n.is_empty() => s(c, "/botActor/name"),
                                n => n,
                            },
                            n => n,
                        },
                        body: s(c, "/body"),
                        created: s(c, "/createdAt"),
                    })
                    .collect();
                c.sort_by(|a, b| a.created.cmp(&b.created));
                c
            })
            .unwrap_or_default(),
    })
}

/// Issue keys of `teams` in `text` ("ENG-12", also "eng-12" as in branch names), in order,
/// each once, upper-cased.
pub fn find_keys(text: &str, teams: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if teams.is_empty() {
        return out;
    }
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let starts = b[i].is_ascii_alphabetic() && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_alphanumeric() {
            j += 1;
        }
        if j < b.len() && b[j] == b'-' {
            let mut k = j + 1;
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            let digits = k - j - 1;
            let ends = k >= b.len() || !b[k].is_ascii_alphanumeric();
            if (1..=7).contains(&digits) && ends && b[j + 1] != b'0' {
                let team = &text[i..j];
                if teams.iter().any(|t| t.eq_ignore_ascii_case(team)) {
                    let key = format!("{}-{}", team.to_ascii_uppercase(), &text[j + 1..k]);
                    if !out.contains(&key) {
                        out.push(key);
                    }
                }
                i = k;
                continue;
            }
        }
        i = j.max(i + 1);
    }
    out
}

/// A branch name usable for `git worktree add -b` (Linear's are, but be safe): `None` if not.
pub fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
}

/// The agent's first message for an issue.
pub fn agent_prompt(d: &Detail) -> String {
    let mut p = format!(
        "Resolve Linear issue {}: {}\n\n",
        d.issue.identifier, d.issue.title
    );
    if !d.description.trim().is_empty() {
        p.push_str(d.description.trim());
        p.push_str("\n\n");
    }
    p.push_str(&format!(
        "Issue: {}\n\nWhen you are done, summarise the change. Mention {} in the commit message.",
        d.issue.url, d.issue.identifier
    ));
    p
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

const ISSUE_FIELDS: &str = "id identifier title url branchName priority priorityLabel updatedAt \
     state { name type color } team { key } assignee { name displayName } cycle { number }";

pub const VIEWER_QUERY: &str = "query FoxGitViewer { viewer { name displayName email \
     organization { name urlKey } teams(first: 100) { nodes { key } } } }";

/// Which issues the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Mine,
    Cycle,
}

pub fn issues_query(scope: Scope) -> (String, Value) {
    let not_done = json!({ "type": { "nin": ["completed", "canceled"] } });
    let filter = match scope {
        Scope::Mine => json!({ "assignee": { "isMe": { "eq": true } }, "state": not_done }),
        Scope::Cycle => json!({
            "cycle": { "isActive": { "eq": true } },
            "team": { "members": { "some": { "isMe": { "eq": true } } } },
        }),
    };
    (
        format!(
            "query FoxGitIssues($filter: IssueFilter) {{ issues(first: 100, orderBy: updatedAt, filter: $filter) {{ nodes {{ {ISSUE_FIELDS} }} }} }}"
        ),
        json!({ "filter": filter }),
    )
}

pub fn issue_query(id: &str) -> (String, Value) {
    (
        format!(
            "query FoxGitIssue($id: String!) {{ issue(id: $id) {{ {ISSUE_FIELDS} description \
             comments(first: 100) {{ nodes {{ body createdAt user {{ name displayName }} botActor {{ name }} }} }} }} }}"
        ),
        json!({ "id": id }),
    )
}

/// One GraphQL call.
pub fn gql(key: &str, query: &str, variables: Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .user_agent("FoxLayers")
        .build()
        .into();
    let mut r = agent
        .post(API)
        .header("Authorization", key.trim())
        .header("Content-Type", "application/json")
        .send_json(json!({ "query": query, "variables": variables }))
        .map_err(|e| format!("Network error: {e}"))?;
    let status = r.status().as_u16();
    let body = r
        .body_mut()
        .with_config()
        .limit(16 << 20)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if status == 401 || (status == 400 && body.contains("AUTHENTICATION_ERROR")) {
        return Err("Linear rejected the API key — check it, or create a new one".into());
    }
    if !(200..300).contains(&status) && v.get("errors").is_none() {
        return Err(format!("Linear: HTTP {status}"));
    }
    Ok(v)
}

// ---------------------------------------------------------------------------
// Keychain + "connected" state shared with the views
// ---------------------------------------------------------------------------

fn save_key(key: &str) -> Result<(), String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER)
        .and_then(|e| e.set_password(key))
        .map_err(|e| e.to_string())
}

fn load_key() -> Option<String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER)
        .and_then(|e| e.get_password())
        .ok()
}

fn delete_key() {
    if let Ok(e) = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER) {
        let _ = e.delete_credential();
    }
}

/// (workspace URL key, team keys) while connected — for the links in History.
static KNOWN: RwLock<Option<(String, Vec<String>)>> = RwLock::new(None);

fn set_known(v: Option<&Viewer>) {
    if let Ok(mut k) = KNOWN.write() {
        *k = v.map(|v| (v.url_key.clone(), v.teams.clone()));
    }
}

pub fn issue_url(url_key: &str, key: &str) -> String {
    format!("https://linear.app/{url_key}/issue/{key}")
}

/// Under a commit message in History: links to the Linear issues it mentions.
pub fn issue_links(ui: &mut egui::Ui, text: &str) {
    let Some((url_key, teams)) = KNOWN.read().ok().and_then(|k| k.clone()) else {
        return;
    };
    let keys = find_keys(text, &teams);
    if keys.is_empty() {
        return;
    }
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Linear").small().color(p.faint));
        for k in keys {
            if ui
                .link(RichText::new(format!("{k} ↗")).small())
                .on_hover_text("Open the issue in Linear")
                .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(issue_url(&url_key, &k)));
            }
        }
    });
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

enum Load<T> {
    Idle,
    Busy,
    Done(T),
    Failed(String),
}

enum Msg {
    Viewer(String, Result<Viewer, String>),
    Issues(Scope, Result<Vec<Issue>, String>),
    Detail(String, Result<Box<Detail>, String>),
}

/// What the Linear page asks the app to do.
pub enum Event {
    /// Start an agent chat on `repo` for the issue (`branch` = Linear's branch name).
    AskAgent {
        repo: PathBuf,
        prompt: String,
        identifier: String,
        branch: String,
    },
}

pub struct Linear {
    key: Option<String>,
    /// The connected account's name (saved: `Saved::linear`).
    pub account: Option<String>,
    viewer: Load<Viewer>,
    lists: HashMap<Scope, (Instant, Load<Vec<Issue>>)>,
    scope: Scope,
    /// "" = all open; else a state type.
    state: &'static str,
    selected: Option<String>,
    details: HashMap<String, Load<Detail>>,
    /// Repository for Ask an agent.
    repo: Option<PathBuf>,
    key_input: String,
    note: Option<(String, bool)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: Option<egui::Context>,
    /// Dev only: made-up data, no network.
    demo: bool,
    /// "Copy branch name" was clicked (a short "copied" note).
    copied: Option<Instant>,
}

impl Default for Linear {
    fn default() -> Self {
        let (tx, rx) = channel();
        Linear {
            key: None,
            account: None,
            viewer: Load::Idle,
            lists: HashMap::new(),
            scope: Scope::Mine,
            state: "",
            selected: None,
            details: HashMap::new(),
            repo: None,
            key_input: String::new(),
            note: None,
            tx,
            rx,
            ctx: None,
            demo: false,
            copied: None,
        }
    }
}

const STATES: [(&str, &str); 5] = [
    ("", "All open"),
    ("started", "In progress"),
    ("unstarted", "Todo"),
    ("backlog", "Backlog"),
    ("triage", "Triage"),
];

impl Linear {
    /// Start-up: `account` = the saved name (the key is read from the keychain only then).
    pub fn new(ctx: &egui::Context, account: Option<String>) -> Self {
        let mut l = Linear {
            account,
            ctx: Some(ctx.clone()),
            ..Default::default()
        };
        if l.account.is_some() {
            l.key = load_key();
            if l.key.is_some() {
                l.load_viewer();
            } else {
                l.account = None;
            }
        }
        l
    }

    pub fn connected(&self) -> bool {
        self.key.is_some() || self.demo
    }

    /// Open issues assigned to you, for Home's Tasks panel (read again every 5 minutes, like
    /// the page's list): `None` while loading, `Some(Err)` when it failed.
    pub fn home_issues(&mut self) -> Option<Result<Vec<Issue>, String>> {
        let stale = self.lists.get(&Scope::Mine).is_none_or(|(at, l)| {
            matches!(l, Load::Idle)
                || (!matches!(l, Load::Busy) && at.elapsed() > Duration::from_secs(300))
        });
        if stale && !self.demo && self.key.is_some() {
            self.load_list(Scope::Mine);
        }
        match self.lists.get(&Scope::Mine).map(|(_, l)| l) {
            Some(Load::Done(v)) => Some(Ok(v
                .iter()
                .filter(|i| i.state_type != "completed" && i.state_type != "canceled")
                .cloned()
                .collect())),
            Some(Load::Failed(e)) => Some(Err(e.clone())),
            _ => None,
        }
    }

    /// Open issues assigned to you, once read (Home's menu; reads nothing itself).
    pub fn home_count(&self) -> Option<usize> {
        match self.lists.get(&Scope::Mine).map(|(_, l)| l) {
            Some(Load::Done(v)) => Some(
                v.iter()
                    .filter(|i| i.state_type != "completed" && i.state_type != "canceled")
                    .count(),
            ),
            _ => None,
        }
    }

    fn spawn(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn load_viewer(&mut self) {
        let Some(key) = self.key.clone() else { return };
        self.viewer = Load::Busy;
        self.spawn(move || {
            let r = gql(&key, VIEWER_QUERY, json!({})).and_then(|b| parse_viewer(&b));
            Msg::Viewer(key, r)
        });
    }

    /// Check a key typed in Settings / the page, and keep it if Linear accepts it.
    fn connect(&mut self, key: String) {
        let key = key.trim().to_string();
        if key.is_empty() {
            self.note = Some(("Paste a personal API key first".into(), false));
            return;
        }
        self.note = Some(("Checking the key…".into(), true));
        self.viewer = Load::Busy;
        self.spawn(move || {
            let r = gql(&key, VIEWER_QUERY, json!({})).and_then(|b| parse_viewer(&b));
            Msg::Viewer(key, r)
        });
    }

    pub fn disconnect(&mut self) {
        delete_key();
        self.key = None;
        self.account = None;
        self.viewer = Load::Idle;
        self.lists.clear();
        self.details.clear();
        self.selected = None;
        self.note = Some((
            "Disconnected — the key was removed from the keychain".into(),
            true,
        ));
        set_known(None);
    }

    fn load_list(&mut self, scope: Scope) {
        let Some(key) = self.key.clone() else { return };
        self.lists.insert(scope, (Instant::now(), Load::Busy));
        self.spawn(move || {
            let (q, vars) = issues_query(scope);
            Msg::Issues(scope, gql(&key, &q, vars).and_then(|b| parse_issues(&b)))
        });
    }

    fn load_detail(&mut self, id: &str) {
        let Some(key) = self.key.clone() else { return };
        self.details.insert(id.to_string(), Load::Busy);
        let id = id.to_string();
        self.spawn(move || {
            let (q, vars) = issue_query(&id);
            Msg::Detail(
                id,
                gql(&key, &q, vars)
                    .and_then(|b| parse_detail(&b))
                    .map(Box::new),
            )
        });
    }

    /// Results from the threads (call every frame). Returns toasts.
    pub fn poll(&mut self) -> Vec<(String, bool)> {
        let mut notes = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Viewer(key, Ok(v)) => {
                    let first = self.key.as_deref() != Some(key.as_str());
                    if first {
                        if let Err(e) = save_key(&key) {
                            notes.push((
                                format!("Connected to Linear, but the keychain said: {e}"),
                                false,
                            ));
                        }
                        self.key = Some(key);
                        self.key_input.clear();
                        self.lists.clear();
                        notes.push((format!("Connected to Linear as {}", v.name), true));
                    }
                    self.note = Some((format!("Connected as {} ({})", v.name, v.org), true));
                    self.account = Some(v.name.clone());
                    set_known(Some(&v));
                    self.viewer = Load::Done(v);
                }
                Msg::Viewer(_, Err(e)) => {
                    self.note = Some((e.clone(), false));
                    self.viewer = Load::Failed(e);
                }
                Msg::Issues(scope, r) => {
                    let l = match r {
                        Ok(v) => Load::Done(v),
                        Err(e) => Load::Failed(e),
                    };
                    self.lists.insert(scope, (Instant::now(), l));
                }
                Msg::Detail(id, r) => {
                    self.details.insert(
                        id,
                        match r {
                            Ok(d) => Load::Done(*d),
                            Err(e) => Load::Failed(e),
                        },
                    );
                }
            }
        }
        notes
    }

    // ------------------------------------------------------------------ UI

    /// The key form (the page when not connected, and Settings).
    fn key_form(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.key_input)
                    .password(true)
                    .hint_text("lin_api_…")
                    .desired_width(260.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let busy = matches!(self.viewer, Load::Busy);
            if (theme::primary_button(ui, "Connect", !busy).clicked() || enter) && !busy {
                let k = self.key_input.clone();
                self.connect(k);
            }
            if busy {
                ui.add(egui::Spinner::new().size(14.0));
            }
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Linear → Settings → Security & access → Personal API keys.")
                    .small()
                    .color(p.faint),
            );
            if ui.link(RichText::new("Create a key ↗").small()).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(KEY_URL));
            }
        });
        ui.label(
            RichText::new("The key stays in your system keychain.")
                .small()
                .color(p.faint),
        );
    }

    /// Settings → Integrations → Linear.
    pub fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Linear").strong());
            if self.connected() {
                let who = match &self.viewer {
                    Load::Done(v) => format!("connected as {} ({})", v.name, v.org),
                    Load::Busy => "checking…".into(),
                    Load::Failed(e) => e.clone(),
                    Load::Idle => self.account.clone().unwrap_or_default(),
                };
                ui.label(RichText::new(who).small().color(p.green));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Disconnect").clicked() {
                        self.disconnect();
                    }
                });
            }
        });
        if !self.connected() {
            self.key_form(ui);
        }
        if let Some((text, ok)) = &self.note {
            if !self.connected() || !ok {
                ui.label(
                    RichText::new(text)
                        .small()
                        .color(if *ok { p.subtext } else { p.red }),
                );
            }
        }
    }

    /// Projects → Inbox → Linear. `repos` = open projects (path, name), the active one first.
    pub fn ui(&mut self, ui: &mut egui::Ui, repos: &[(PathBuf, String)]) -> Vec<Event> {
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("linear_page")
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| self.page(ui, repos),
        )
        .inner
    }

    fn page(&mut self, ui: &mut egui::Ui, repos: &[(PathBuf, String)]) -> Vec<Event> {
        let mut out = Vec::new();
        let p = pal(ui);
        if !self.connected() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("◆").size(32.0).color(p.purple));
                ui.label(RichText::new("Linear issues").size(18.0).strong().color(p.text_strong));
                ui.label(
                    RichText::new("Connect Linear with a personal API key to see the issues assigned to you and your team's cycle — and hand one to an agent.")
                        .color(p.subtext),
                );
                ui.add_space(10.0);
            });
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - 420.0) / 2.0).max(0.0));
                ui.vertical(|ui| self.key_form(ui));
            });
            if let Some((text, ok)) = &self.note {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(text).color(if *ok { p.subtext } else { p.red }));
                });
            }
            return out;
        }
        // the list, refreshed every 5 minutes while shown
        let stale = self.lists.get(&self.scope).is_none_or(|(at, l)| {
            matches!(l, Load::Idle)
                || (!matches!(l, Load::Busy) && at.elapsed() > Duration::from_secs(300))
        });
        if stale && !self.demo {
            self.load_list(self.scope);
        }
        if let Some(id) = self.selected.clone() {
            self.detail_ui(ui, &id, repos, &mut out);
            return out;
        }
        ui.horizontal(|ui| {
            let mut idx = usize::from(self.scope == Scope::Cycle);
            if theme::segmented(ui, &["Assigned to me", "Active cycle"], &mut idx) {
                self.scope = if idx == 1 { Scope::Cycle } else { Scope::Mine };
            }
            egui::ComboBox::from_id_salt("linear_state")
                .selected_text(
                    STATES
                        .iter()
                        .find(|s| s.0 == self.state)
                        .map(|s| s.1)
                        .unwrap_or("All open"),
                )
                .show_ui(ui, |ui| {
                    for (v, label) in STATES {
                        ui.selectable_value(&mut self.state, v, label);
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⟳").on_hover_text("Refresh").clicked() && !self.demo {
                    self.load_list(self.scope);
                }
                if let Load::Done(v) = &self.viewer {
                    ui.label(
                        RichText::new(format!("{} · {}", v.name, v.org))
                            .small()
                            .color(p.faint),
                    );
                }
            });
        });
        ui.add_space(8.0);
        let mut open: Option<String> = None;
        match self.lists.get(&self.scope).map(|(_, l)| l) {
            None | Some(Load::Idle) | Some(Load::Busy) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Loading issues…").color(p.faint));
                });
            }
            Some(Load::Failed(e)) => {
                ui.label(RichText::new(e).color(p.red));
            }
            Some(Load::Done(list)) => {
                let shown: Vec<&Issue> = list
                    .iter()
                    .filter(|i| self.state.is_empty() || i.state_type == self.state)
                    .filter(|i| {
                        self.scope == Scope::Cycle
                            || (i.state_type != "completed" && i.state_type != "canceled")
                    })
                    .collect();
                if shown.is_empty() {
                    ui.label(
                        RichText::new(match self.scope {
                            Scope::Mine => "Nothing assigned to you here.",
                            Scope::Cycle => "No issues in your teams' active cycles here.",
                        })
                        .color(p.faint),
                    );
                }
                let row_h = 40.0;
                egui::ScrollArea::vertical()
                    .id_salt("linear_list")
                    .auto_shrink([false, true])
                    .show_rows(ui, row_h, shown.len(), |ui, range| {
                        for issue in &shown[range] {
                            if issue_row(ui, issue, row_h).clicked() {
                                open = Some(issue.identifier.clone());
                            }
                        }
                    });
            }
        }
        if let Some(id) = open {
            if !self.details.contains_key(&id) && !self.demo {
                self.load_detail(&id);
            }
            self.selected = Some(id);
        }
        out
    }

    fn detail_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        repos: &[(PathBuf, String)],
        out: &mut Vec<Event>,
    ) {
        let p = pal(ui);
        if ui.button("← Issues").clicked() {
            self.selected = None;
            return;
        }
        ui.add_space(6.0);
        let mut reload = false;
        match self.details.get(id) {
            None | Some(Load::Idle) | Some(Load::Busy) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new(format!("Loading {id}…")).color(p.faint));
                });
            }
            Some(Load::Failed(e)) => {
                ui.label(RichText::new(e).color(p.red));
                reload = ui.button("Try again").clicked();
            }
            Some(Load::Done(d)) => {
                let d = d.clone();
                let i = &d.issue;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&i.identifier).monospace().color(p.faint));
                    state_pill(ui, i);
                    if i.priority > 0 {
                        ui.label(
                            RichText::new(&i.priority_label)
                                .small()
                                .color(priority_color(i.priority, p)),
                        );
                    }
                    if let Some(c) = i.cycle {
                        ui.label(RichText::new(format!("cycle {c}")).small().color(p.faint));
                    }
                    if !i.assignee.is_empty() {
                        ui.label(
                            RichText::new(format!("· {}", i.assignee))
                                .small()
                                .color(p.subtext),
                        );
                    }
                });
                ui.label(
                    RichText::new(&i.title)
                        .size(18.0)
                        .strong()
                        .color(p.text_strong),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if self
                        .repo
                        .as_ref()
                        .is_none_or(|r| !repos.iter().any(|(p, _)| p == r))
                    {
                        self.repo = repos.first().map(|(p, _)| p.clone());
                    }
                    let ask = ui.add_enabled(
                        self.repo.is_some(),
                        egui::Button::new(
                            RichText::new("✨ Ask an agent").strong().color(p.on_accent),
                        )
                        .fill(p.accent)
                        .stroke(egui::Stroke::NONE)
                        .min_size(vec2(0.0, 28.0)),
                    );
                    if ask
                        .on_hover_text(format!(
                            "Start an agent chat with this issue as its task, on the branch {}",
                            i.branch
                        ))
                        .on_disabled_hover_text("Open the repository as a tab first")
                        .clicked()
                    {
                        if let Some(repo) = self.repo.clone() {
                            out.push(Event::AskAgent {
                                repo,
                                prompt: agent_prompt(&d),
                                identifier: i.identifier.clone(),
                                branch: i.branch.clone(),
                            });
                        }
                    }
                    let current = repos
                        .iter()
                        .find(|(p, _)| Some(p) == self.repo.as_ref())
                        .map(|(_, n)| n.clone())
                        .unwrap_or_else(|| "no open project".into());
                    egui::ComboBox::from_id_salt("linear_repo")
                        .selected_text(format!("in {current}"))
                        .show_ui(ui, |ui| {
                            for (path, name) in repos {
                                ui.selectable_value(&mut self.repo, Some(path.clone()), name);
                            }
                        });
                    if ui
                        .button("Copy branch name")
                        .on_hover_text(&i.branch)
                        .clicked()
                    {
                        ui.ctx().copy_text(i.branch.clone());
                        self.copied = Some(Instant::now());
                    }
                    if ui.button("Open in Linear ↗").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&i.url));
                    }
                    if let Some(at) = self.copied.filter(|t| t.elapsed() < Duration::from_secs(3)) {
                        ui.label(
                            RichText::new(format!("✔ copied {}", i.branch))
                                .small()
                                .color(p.green),
                        );
                        ui.ctx().request_repaint_after(
                            Duration::from_secs(3).saturating_sub(at.elapsed()),
                        );
                    }
                });
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt(("linear_detail", id))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .fill(p.surface0)
                            .corner_radius(8.0)
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if d.description.trim().is_empty() {
                                    ui.label(RichText::new("No description.").color(p.faint));
                                } else {
                                    crate::markdown::show(ui, &d.description);
                                }
                            });
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(format!("COMMENTS ({})", d.comments.len()))
                                .small()
                                .strong()
                                .color(p.faint),
                        );
                        for c in &d.comments {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&c.author).strong().color(p.text_strong));
                                ui.label(
                                    RichText::new(crate::hub::ago(&c.created))
                                        .small()
                                        .color(p.faint),
                                );
                            });
                            crate::markdown::show(ui, &c.body);
                        }
                    });
            }
        }
        if reload {
            self.load_detail(id);
        }
    }

    /// Dev only (`FOXGIT_DEMO=linear[:detail]`): made-up issues, no network.
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, detail: bool) {
        self.demo = true;
        let v = Viewer {
            name: "Mali".into(),
            email: "mali@example.com".into(),
            org: "Shop Inc".into(),
            url_key: "shop".into(),
            teams: vec!["ENG".into(), "WEB".into()],
        };
        set_known(Some(&v));
        self.viewer = Load::Done(v);
        let mk =
            |n: u32, title: &str, state: &str, ty: &str, color: &str, prio: u8, label: &str| {
                Issue {
                    id: format!("id-{n}"),
                    identifier: format!("ENG-{n}"),
                    title: title.into(),
                    url: format!("https://linear.app/shop/issue/ENG-{n}"),
                    branch: format!(
                        "mali/eng-{n}-{}",
                        crate::agents::slug(title, 0)
                            .rsplit_once('-')
                            .map(|x| x.0)
                            .unwrap_or("x")
                    ),
                    state: state.into(),
                    state_type: ty.into(),
                    state_color: color.into(),
                    priority: prio,
                    priority_label: label.into(),
                    team: "ENG".into(),
                    assignee: "Mali".into(),
                    cycle: Some(12),
                    updated: (chrono::Utc::now() - chrono::Duration::hours(n as i64 % 30))
                        .to_rfc3339(),
                }
            };
        let list = vec![
            mk(
                142,
                "Checkout fails with an empty cart",
                "In Progress",
                "started",
                "#f2c94c",
                1,
                "Urgent",
            ),
            mk(
                139,
                "Rate limit the public API",
                "Todo",
                "unstarted",
                "#e2e2e2",
                2,
                "High",
            ),
            mk(
                131,
                "Dark mode for the admin pages",
                "Backlog",
                "backlog",
                "#bec2c8",
                4,
                "Low",
            ),
            mk(
                127,
                "Orders export times out for big shops",
                "In Review",
                "started",
                "#5e6ad2",
                3,
                "Medium",
            ),
            mk(
                120,
                "Flaky test: payments webhook retries",
                "Todo",
                "unstarted",
                "#e2e2e2",
                0,
                "No priority",
            ),
        ];
        let first = list[0].clone();
        self.lists
            .insert(Scope::Mine, (Instant::now(), Load::Done(list.clone())));
        self.lists
            .insert(Scope::Cycle, (Instant::now(), Load::Done(list)));
        self.details.insert(
            first.identifier.clone(),
            Load::Done(Detail {
                issue: first.clone(),
                description: "When the cart is empty, **Checkout** throws instead of showing the empty state.\n\n1. Open the shop\n2. Remove every item\n3. Click Checkout\n\nExpected: \"Your cart is empty\". `src/cart.rs` looks involved.".into(),
                comments: vec![
                    Comment { author: "Ann".into(), body: "Seen in production since Friday's release.".into(), created: (chrono::Utc::now() - chrono::Duration::hours(20)).to_rfc3339() },
                    Comment { author: "Mali".into(), body: "Taking this one.".into(), created: (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339() },
                ],
            }),
        );
        if detail {
            self.selected = Some(first.identifier);
        }
    }
}

fn priority_color(p: u8, pal: &theme::Palette) -> egui::Color32 {
    match p {
        1 => pal.red,
        2 => pal.yellow,
        3 => pal.accent_hover,
        _ => pal.faint,
    }
}

fn hex(c: &str) -> Option<egui::Color32> {
    let c = c.strip_prefix('#')?;
    if c.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(c, 16).ok()?;
    Some(egui::Color32::from_rgb(
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
    ))
}

fn state_pill(ui: &mut egui::Ui, i: &Issue) {
    let p = pal(ui);
    let c = hex(&i.state_color).unwrap_or(p.subtext);
    egui::Frame::new()
        .fill(theme::alpha(c, 0.18))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(&i.state).small().color(c));
        });
}

/// One row of the list (uniform height for `show_rows`).
fn issue_row(ui: &mut egui::Ui, i: &Issue, h: f32) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    }
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter_at(rect);
    let c = hex(&i.state_color).unwrap_or(p.subtext);
    let cy = rect.center().y;
    let small = egui::FontId::proportional(11.5);
    painter.circle_filled(egui::pos2(rect.left() + 14.0, cy), 4.5, c);
    painter.text(
        egui::pos2(rect.left() + 28.0, cy),
        egui::Align2::LEFT_CENTER,
        &i.identifier,
        egui::FontId::monospace(11.5),
        p.faint,
    );
    // right side, from the edge inwards: updated · priority · state
    let mut x = rect.right() - 10.0;
    let mut right = |text: &str, color: egui::Color32| {
        let r = painter.text(
            egui::pos2(x, cy),
            egui::Align2::RIGHT_CENTER,
            text,
            small.clone(),
            color,
        );
        x = r.left() - 10.0;
    };
    right(&crate::hub::ago(&i.updated), p.faint);
    if i.priority > 0 {
        right(&i.priority_label, priority_color(i.priority, p));
    }
    right(&i.state, c);
    let left = rect.left() + 110.0;
    let g = painter.layout(
        i.title.clone(),
        egui::FontId::proportional(13.5),
        p.text_strong,
        f32::INFINITY,
    );
    painter
        .with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(left, rect.top()),
            egui::pos2((x - 4.0).max(left), rect.bottom()),
        ))
        .galley(egui::pos2(left, cy - g.size().y / 2.0), g, p.text_strong);
    resp.on_hover_text(format!("{} — {}", i.identifier, i.title))
}

/// The Inbox page's switch between GitHub, Linear and ClickUp (kept in egui memory): 0 GitHub,
/// 1 Linear, 2 ClickUp.
pub fn inbox_switch(ui: &mut egui::Ui) -> usize {
    let id = egui::Id::unique("inbox_source_tab");
    let mut idx: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0);
    let changed = ui
        .scope_builder(egui::UiBuilder::new().id_salt("inbox_source"), |ui| {
            ui.horizontal(|ui| theme::segmented(ui, &["GitHub", "Linear", "ClickUp"], &mut idx))
                .inner
        })
        .inner;
    if changed {
        ui.data_mut(|d| d.insert_temp(id, idx));
    }
    ui.add_space(8.0);
    idx
}

/// Show this source (see [`inbox_switch`]) in the Inbox page.
pub fn show_source(ctx: &egui::Context, idx: usize) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("inbox_source_tab"), idx));
}

/// The source the Inbox page shows (see [`inbox_switch`]).
pub fn shown_source(ctx: &egui::Context) -> usize {
    ctx.data(|d| d.get_temp(egui::Id::unique("inbox_source_tab")))
        .unwrap_or(0)
}

/// Dev only: show Linear in the Inbox page.
#[cfg(debug_assertions)]
pub fn show_in_inbox(ctx: &egui::Context) {
    show_source(ctx, 1);
}

/// `branch`, or `branch-2`, `-3` … if the repository has a branch of that name already.
pub fn free_branch(repo: &std::path::Path, branch: &str) -> String {
    let Ok(r) = git2::Repository::open(repo) else {
        return branch.to_string();
    };
    let taken = |b: &str| r.find_branch(b, git2::BranchType::Local).is_ok();
    if !taken(branch) {
        return branch.to_string();
    }
    (2..100)
        .map(|n| format!("{branch}-{n}"))
        .find(|b| !taken(b))
        .unwrap_or_else(|| format!("{branch}-{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_viewer_issues_and_detail() {
        let viewer = json!({"data": {"viewer": {"name": "Mali Suk", "displayName": "mali", "email": "m@x.io",
            "organization": {"name": "Shop", "urlKey": "shop"}, "teams": {"nodes": [{"key": "ENG"}, {"key": "WEB"}]}}}});
        let v = parse_viewer(&viewer).unwrap();
        assert_eq!(v.name, "mali");
        assert_eq!(v.url_key, "shop");
        assert_eq!(v.teams, vec!["ENG", "WEB"]);
        let issues = json!({"data": {"issues": {"nodes": [
            {"id": "u1", "identifier": "ENG-12", "title": "Fix login", "url": "https://linear.app/shop/issue/ENG-12/fix-login",
             "branchName": "mali/eng-12-fix-login", "priority": 2.0, "priorityLabel": "High", "updatedAt": "2026-12-01T10:00:00.000Z",
             "state": {"name": "In Progress", "type": "started", "color": "#f2c94c"}, "team": {"key": "ENG"},
             "assignee": {"name": "Mali Suk", "displayName": "mali"}, "cycle": {"number": 7.0}},
            {"id": "u2", "identifier": "WEB-3", "title": "No cycle", "url": "u", "branchName": "b", "priority": 0, "priorityLabel": "No priority",
             "updatedAt": "2026-11-01T10:00:00Z", "state": {"name": "Backlog", "type": "backlog", "color": "#bec2c8"},
             "team": {"key": "WEB"}, "assignee": null, "cycle": null}
        ]}}});
        let list = parse_issues(&issues).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].branch, "mali/eng-12-fix-login");
        assert_eq!(list[0].state_type, "started");
        assert_eq!((list[0].priority, list[0].cycle), (2, Some(7)));
        assert_eq!(list[0].assignee, "mali");
        assert_eq!((list[1].cycle, list[1].assignee.as_str()), (None, ""));
        let detail = json!({"data": {"issue": {"id": "u1", "identifier": "ENG-12", "title": "Fix login", "url": "https://linear.app/shop/issue/ENG-12",
        "branchName": "mali/eng-12-fix-login", "priority": 1, "priorityLabel": "Urgent", "updatedAt": "2026-12-01T10:00:00Z",
        "state": {"name": "Todo", "type": "unstarted", "color": "#e2e2e2"}, "team": {"key": "ENG"}, "assignee": null, "cycle": null,
        "description": "Steps:\n1. log in",
        "comments": {"nodes": [
            {"body": "second", "createdAt": "2026-12-02T10:00:00Z", "user": {"name": "Ann", "displayName": "ann"}, "botActor": null},
            {"body": "first", "createdAt": "2026-12-01T10:00:00Z", "user": null, "botActor": {"name": "GitHub"}}
        ]}}}});
        let d = parse_detail(&detail).unwrap();
        assert_eq!(d.description, "Steps:\n1. log in");
        assert_eq!(d.comments.len(), 2);
        assert_eq!(
            (d.comments[0].body.as_str(), d.comments[0].author.as_str()),
            ("first", "GitHub"),
            "oldest first"
        );
        assert_eq!(d.comments[1].author, "ann");
        let p = agent_prompt(&d);
        assert!(
            p.starts_with("Resolve Linear issue ENG-12: Fix login\n\nSteps:"),
            "{p}"
        );
        assert!(p.contains("https://linear.app/shop/issue/ENG-12"));
    }

    #[test]
    fn graphql_errors_and_empty_answers() {
        let e = json!({"errors": [{"message": "Authentication required, not authenticated", "extensions": {"type": "authentication error", "userPresentableMessage": "You need to authenticate."}}]});
        assert_eq!(
            parse_viewer(&e).unwrap_err(),
            "Linear: You need to authenticate."
        );
        let e = json!({"errors": [{"message": "Entity not found: Issue"}], "data": null});
        assert_eq!(
            parse_detail(&e).unwrap_err(),
            "Linear: Entity not found: Issue"
        );
        assert!(parse_issues(&json!({"data": null})).is_err());
        assert_eq!(
            parse_issues(&json!({"data": {"issues": {"nodes": []}}})).unwrap(),
            vec![]
        );
    }

    #[test]
    fn finds_issue_keys_of_known_teams_only() {
        let teams = vec!["ENG".to_string(), "WEB2".to_string()];
        assert_eq!(
            find_keys(
                "ENG-12: fix login (see eng-7, WEB2-301)\n\nMerge branch 'mali/eng-12-fix-login'",
                &teams
            ),
            vec!["ENG-12", "ENG-7", "WEB2-301"]
        );
        // not issue keys
        assert!(find_keys("UTF-8 SHA-256 ISO-8601 ENG-0 ENG-12a xENG-5 ENG-", &teams).is_empty());
        assert_eq!(find_keys("(ENG-1)", &teams), vec!["ENG-1"]);
        assert!(
            find_keys("ENG-12", &[]).is_empty(),
            "nothing without Linear"
        );
        assert_eq!(find_keys("ไทย ENG-99 ✓", &teams), vec!["ENG-99"]);
        assert_eq!(
            issue_url("shop", "ENG-1"),
            "https://linear.app/shop/issue/ENG-1"
        );
    }

    #[test]
    fn queries_ask_for_what_the_parsers_read() {
        let (q, vars) = issues_query(Scope::Mine);
        assert!(
            q.contains("issues(first: 100, orderBy: updatedAt, filter: $filter)")
                && q.contains("branchName")
        );
        assert_eq!(vars["filter"]["assignee"]["isMe"]["eq"], true);
        assert_eq!(vars["filter"]["state"]["type"]["nin"][0], "completed");
        let (_, vars) = issues_query(Scope::Cycle);
        assert_eq!(vars["filter"]["cycle"]["isActive"]["eq"], true);
        assert_eq!(
            vars["filter"]["team"]["members"]["some"]["isMe"]["eq"],
            true
        );
        let (q, vars) = issue_query("ENG-12");
        assert!(q.contains("issue(id: $id)") && q.contains("comments(first: 100)"));
        assert_eq!(vars["id"], "ENG-12");
        assert!(VIEWER_QUERY.contains("urlKey") && VIEWER_QUERY.contains("teams(first: 100)"));
    }

    #[test]
    fn branch_names() {
        assert!(valid_branch("mali/eng-12-fix-login"));
        for bad in ["", "-x", "a..b", "a b", "a~1", "x.lock", "a/", "@{u}"] {
            assert!(!valid_branch(bad), "{bad:?}");
        }
        let t = tempfile::tempdir().unwrap();
        let r = git2::Repository::init(t.path()).unwrap();
        let sig = git2::Signature::now("T", "t@x").unwrap();
        let tree = r
            .find_tree(r.index().unwrap().write_tree().unwrap())
            .unwrap();
        let c = r.commit(Some("HEAD"), &sig, &sig, "m", &tree, &[]).unwrap();
        let c = r.find_commit(c).unwrap();
        assert_eq!(free_branch(t.path(), "eng-1-x"), "eng-1-x");
        r.branch("eng-1-x", &c, false).unwrap();
        assert_eq!(free_branch(t.path(), "eng-1-x"), "eng-1-x-2");
    }

    /// `LINEAR_API_KEY=lin_api_… cargo test linear_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn linear_live() {
        let key = std::env::var("LINEAR_API_KEY").expect("set LINEAR_API_KEY");
        let v = parse_viewer(&gql(&key, VIEWER_QUERY, json!({})).unwrap()).unwrap();
        println!("viewer: {v:?}");
        let (q, vars) = issues_query(Scope::Mine);
        let list = parse_issues(&gql(&key, &q, vars).unwrap()).unwrap();
        println!("{} assigned issues", list.len());
        if let Some(i) = list.first() {
            let (q, vars) = issue_query(&i.identifier);
            let d = parse_detail(&gql(&key, &q, vars).unwrap()).unwrap();
            assert_eq!(d.issue.identifier, i.identifier);
        }
        let bad = gql("lin_api_nope", VIEWER_QUERY, json!({})).and_then(|b| parse_viewer(&b));
        assert!(bad.is_err());
    }
}
