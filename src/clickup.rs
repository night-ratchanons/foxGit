//! ClickUp tasks: personal API token in the OS keychain (like Linear's key), validated with
//! `GET /user`; Projects → Inbox → ClickUp lists the tasks assigned to you (workspace, space /
//! list, status and text filters), with a checkbox per row. Ticked tasks go to an AI agent —
//! **one by one** in one chat (the others become its Steps) or **side by side** (a chat each) —
//! in the repository their ClickUp List is mapped to. FoxLayers writes back what you allowed when
//! starting: the status (e.g. "in progress"), the checklist items the agent says it finished
//! (its ```` ```clickup-done ```` block), a short comment when done and the PR link.
//!
//! API: REST v2 at https://api.clickup.com/api/v2 with `Authorization: <token>` (no "Bearer"
//! for personal `pk_…` tokens). All network on threads, results over a channel (`ClickUp::poll`,
//! like linear.rs); a 429 waits for `X-RateLimit-Reset` and tries again. Parsing, queries,
//! prompts and the write-back plans are pure and unit-tested (`work.rs`); `cargo test
//! clickup_live -- --ignored` with `CLICKUP_API_TOKEN` set checks the real API (read-only).
//!
//! Children: `work.rs` (prompts, ```` ```clickup-done ```` parsing, checklist matching, branch
//! names, status choice, write-back plans — pure), `page.rs` (the Inbox page: list, detail,
//! start bar, repository mapping), `listview.rs` (the List view: grouping, columns, the row /
//! header / avatar / flag / tag painters), `settings.rs` (Settings → Integrations → ClickUp).

mod listview;
mod page;
mod settings;
pub mod watch;
pub mod work;

use crate::agents::AgentKind;
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::RwLock;
use std::time::{Duration, Instant};

pub use work::{Call, Link, Prepared};

pub const API: &str = "https://api.clickup.com/api/v2";
// keeps the app's old name (FoxGit), so saved tokens still load after the rename
const KEYCHAIN_SERVICE: &str = "FoxGit ClickUp";
const KEYCHAIN_USER: &str = "api-token";
/// ClickUp → avatar → Settings → Apps → API Token.
pub const TOKEN_URL: &str = "https://app.clickup.com/settings/apps";
/// Pages of 100 tasks read for the list at most.
const MAX_PAGES: u32 = 5;

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Default)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Team {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub name: String,
    pub color: String,
    /// open / custom / done / closed
    pub kind: String,
    pub order: i64,
}

impl Status {
    /// Done or closed (not "open" work any more).
    pub fn finished(&self) -> bool {
        self.kind == "closed" || self.kind == "done"
    }
}

/// A person a task is assigned to (`assignees[]`; pictures aren't downloaded — initials).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Assignee {
    pub id: u64,
    pub name: String,
    /// ClickUp's own initials ("MS"); empty = from the name (`initials()`).
    pub initials: String,
    /// "#7b68ee" (may be empty: then a colour from the name).
    pub color: String,
}

impl Assignee {
    pub fn initials(&self) -> String {
        match self.initials.trim() {
            "" => initials_of(&self.name),
            i => i.chars().take(2).collect::<String>().to_uppercase(),
        }
    }

    /// Stable within a workspace: the user id, else the name.
    pub fn key(&self) -> String {
        if self.id > 0 {
            self.id.to_string()
        } else {
            self.name.to_lowercase()
        }
    }
}

/// "Mali Srisuk" → "MS", "mali" → "M", "" → "?" (Thai leading vowels are skipped: "เอก" → "อ").
pub fn initials_of(name: &str) -> String {
    let first = |w: &str| {
        w.chars()
            .find(|c| c.is_alphanumeric() && !('\u{0E40}'..='\u{0E44}').contains(c))
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default()
    };
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|w| !w.is_empty())
        .collect();
    let out = match words.as_slice() {
        [] => String::new(),
        [one] => first(one),
        [a, .., b] => format!("{}{}", first(a), first(b)),
    };
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// A task tag (`tags[] { name, tag_fg, tag_bg }`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Tag {
    pub name: String,
    /// Text / background colours ("#800000"; ClickUp often sends the same one twice).
    pub fg: String,
    pub bg: String,
}

/// A space, folder or list: id + name. A space's lists (`ClickUp::lists`) also say their folder
/// (`name` is then "Folder / List"; folderless lists have no folder).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Place {
    pub id: String,
    pub name: String,
    pub folder_id: String,
    pub folder: String,
}

impl Place {
    /// A list's own name, without "Folder / ".
    pub fn short_name(&self) -> &str {
        if self.folder.is_empty() {
            return &self.name;
        }
        self.name
            .strip_prefix(&format!("{} / ", self.folder))
            .unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Task {
    pub id: String,
    pub custom_id: Option<String>,
    pub name: String,
    pub status: Status,
    /// 1 urgent, 2 high, 3 normal, 4 low, 0 none.
    pub priority: u8,
    pub priority_label: String,
    pub assignees: Vec<Assignee>,
    pub tags: Vec<Tag>,
    /// Unix milliseconds.
    pub due: Option<i64>,
    pub updated: Option<i64>,
    /// Unix milliseconds.
    pub created: Option<i64>,
    pub url: String,
    pub list: Place,
    pub folder: Place,
    pub space: String,
    pub team: String,
    pub parent: Option<String>,
}

impl Task {
    /// How the task is shown and named: its custom id ("DEV-12"), else `#id`.
    pub fn key(&self) -> String {
        match &self.custom_id {
            Some(c) if !c.is_empty() => c.clone(),
            _ => format!("#{}", self.id),
        }
    }

    /// The reference ClickUp's GitHub integration links in commits: the custom id or `CU-<id>`.
    pub fn commit_ref(&self) -> String {
        match &self.custom_id {
            Some(c) if !c.is_empty() => c.clone(),
            _ => format!("CU-{}", self.id),
        }
    }
}

/// A checklist item (saved with an agent chat, to tick it later).
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct CheckItem {
    #[serde(default)]
    pub checklist: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub resolved: bool,
    /// Nesting (0 = top level).
    #[serde(default)]
    pub depth: u8,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Checklist {
    pub id: String,
    pub name: String,
    pub items: Vec<CheckItem>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Comment {
    pub author: String,
    /// The author's initials / colour (for the avatar).
    pub initials: String,
    pub color: String,
    pub text: String,
    pub date: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Detail {
    pub task: Task,
    /// Markdown description (or the plain text when there's none).
    pub markdown: String,
    pub checklists: Vec<Checklist>,
    pub subtasks: Vec<Task>,
    /// Newest first.
    pub comments: Vec<Comment>,
}

impl Detail {
    pub fn items(&self) -> Vec<CheckItem> {
        self.checklists
            .iter()
            .flat_map(|c| c.items.iter().cloned())
            .collect()
    }
}

/// A space and its lists (folders flattened: "Folder / List").
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Space {
    pub id: String,
    pub name: String,
}

// ---------------------------------------------------------------------------
// Saved settings (`Saved::clickup`)
// ---------------------------------------------------------------------------

/// The repository a ClickUp List's tasks are worked on in.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ListRepo {
    pub list_id: String,
    pub list: String,
    pub space_id: String,
    pub space: String,
    pub repo: PathBuf,
}

/// The repository for every List of a Space that has no mapping of its own.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SpaceRepo {
    pub space_id: String,
    pub space: String,
    pub repo: PathBuf,
}

/// A task's List on a project's Tasks page: linked to this project, to another one, or to none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Here,
    Elsewhere,
    /// Not linked yet: shown on every project's page (the first start asks, or "Link here").
    Unlinked,
}

/// Everything ClickUp remembers (the token itself lives in the keychain).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// The connected account's name.
    pub account: Option<String>,
    /// Workspace (team) id.
    pub team: Option<String>,
    pub lists: Vec<ListRepo>,
    pub spaces: Vec<SpaceRepo>,
    /// The "in progress" status picked per List: (list id, status name).
    pub statuses: Vec<(String, String)>,
    /// Each project's Tasks page remembers its own filters (key = the project's path; "" =
    /// Inbox / Home).
    pub filters: Vec<(String, Filter)>,
    /// Write-back defaults (all on at first) for projects that haven't picked their own in the
    /// start bar (`ProjectPrefs::move_status` …; `write_opts`).
    pub move_status: bool,
    pub tick: bool,
    pub comment: bool,
    /// The task list's grouping (`listview::GroupBy::key`; "" = by status).
    pub group_by: String,
    /// The "done" status picked per List: (list id, status name; "" = don't move).
    pub done_statuses: Vec<(String, String)>,
    /// Start-from branch and pull-request choices per project.
    pub projects: Vec<ProjectPrefs>,
    /// Watched Lists: new / reopened / assigned tasks raise alerts (`watch.rs`).
    pub watch: watch::Watch,
}

/// What the start bar remembers for a project.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectPrefs {
    pub repo: PathBuf,
    /// The branch chats start from ("" = `Branches::start_default`).
    pub start: String,
    /// "Work right on [start]" instead of a new `cu/…` branch: the agent still works in its
    /// own copy, and its commits go onto `start` when it's done.
    pub direct: bool,
    /// Open a pull request when the chat is done.
    pub pr: bool,
    /// Its base ("" = `Branches::pr_default`).
    pub pr_base: String,
    pub draft: bool,
    /// Merge into a branch when the chat is done (not with `pr`): which one ("" =
    /// `Branches::pr_default`), and push it after.
    pub merge: bool,
    pub merge_into: String,
    pub merge_push: bool,
    /// The agent and model this project's chats start with (None = the last one used).
    pub agent: Option<AgentKind>,
    pub model: Option<String>,
    /// "Move to" / "Tick" / "Comment" for this project (None = `Config::move_status` …, the
    /// defaults in Settings).
    pub move_status: Option<bool>,
    pub tick: Option<bool>,
    pub comment: Option<bool>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            account: None,
            team: None,
            lists: Vec::new(),
            spaces: Vec::new(),
            filters: Vec::new(),
            statuses: Vec::new(),
            move_status: true,
            tick: true,
            comment: true,
            group_by: String::new(),
            done_statuses: Vec::new(),
            projects: Vec::new(),
            watch: watch::Watch::default(),
        }
    }
}

impl Config {
    /// The repository for a task of this list / space: the list's own mapping, else the space's.
    pub fn repo_for(&self, list_id: &str, space_id: &str) -> Option<&PathBuf> {
        self.lists
            .iter()
            .find(|l| l.list_id == list_id)
            .map(|l| &l.repo)
            .or_else(|| {
                self.spaces
                    .iter()
                    .find(|s| !space_id.is_empty() && s.space_id == space_id)
                    .map(|s| &s.repo)
            })
    }

    /// Where a task of this list / space stands for a project's Tasks page.
    pub fn scope(&self, list_id: &str, space_id: &str, project: &std::path::Path) -> Scope {
        match self.repo_for(list_id, space_id) {
            Some(r) if crate::shell::model::same(r, project) => Scope::Here,
            Some(_) => Scope::Elsewhere,
            None => Scope::Unlinked,
        }
    }

    /// The filters remembered for a project's page ("" = Inbox / Home).
    pub fn filter_for(&self, key: &str) -> Option<&Filter> {
        self.filters.iter().find(|(k, _)| k == key).map(|(_, f)| f)
    }

    pub fn set_filter(&mut self, key: &str, f: Filter) {
        self.filters.retain(|(k, _)| k != key);
        self.filters.push((key.to_string(), f));
    }

    /// A project's first look: its own Space when it's linked to one, or the Space (and the List,
    /// when there's only one) of the Lists linked to it; else everything.
    pub fn default_filter(&self, project: &std::path::Path) -> Filter {
        let mut f = Filter::default();
        let same = |r: &PathBuf| crate::shell::model::same(r, project);
        if let Some(s) = self.spaces.iter().find(|s| same(&s.repo)) {
            f.space = Some(s.space_id.clone());
            return f;
        }
        let lists: Vec<&ListRepo> = self.lists.iter().filter(|l| same(&l.repo)).collect();
        if let Some(first) = lists.first() {
            if !first.space_id.is_empty() && lists.iter().all(|l| l.space_id == first.space_id) {
                f.space = Some(first.space_id.clone());
            }
            if lists.len() == 1 {
                f.list = Some(first.list_id.clone());
            }
        }
        f
    }

    pub fn set_list_repo(&mut self, m: ListRepo) {
        self.lists.retain(|l| l.list_id != m.list_id);
        self.lists.push(m);
    }

    pub fn set_space_repo(&mut self, m: SpaceRepo) {
        self.spaces.retain(|s| s.space_id != m.space_id);
        self.spaces.push(m);
    }

    pub fn status_for(&self, list_id: &str) -> Option<&str> {
        self.statuses
            .iter()
            .find(|(l, _)| l == list_id)
            .map(|(_, s)| s.as_str())
    }

    pub fn set_status(&mut self, list_id: &str, status: &str) {
        self.statuses.retain(|(l, _)| l != list_id);
        self.statuses
            .push((list_id.to_string(), status.to_string()));
    }

    pub fn done_status_for(&self, list_id: &str) -> Option<&str> {
        self.done_statuses
            .iter()
            .find(|(l, _)| l == list_id)
            .map(|(_, s)| s.as_str())
    }

    pub fn set_done_status(&mut self, list_id: &str, status: &str) {
        self.done_statuses.retain(|(l, _)| l != list_id);
        self.done_statuses
            .push((list_id.to_string(), status.to_string()));
    }

    /// The project's remembered choices (defaults when there are none yet).
    pub fn prefs(&self, repo: &std::path::Path) -> ProjectPrefs {
        self.projects
            .iter()
            .find(|p| crate::shell::model::same(&p.repo, repo))
            .cloned()
            .unwrap_or_else(|| ProjectPrefs {
                repo: repo.to_path_buf(),
                ..Default::default()
            })
    }

    pub fn set_prefs(&mut self, p: ProjectPrefs) {
        self.projects
            .retain(|x| !crate::shell::model::same(&x.repo, &p.repo));
        self.projects.push(p);
    }

    /// What chats of this project write back to ClickUp: its own choices, else the defaults.
    pub fn write_opts(&self, repo: &std::path::Path) -> work::WriteOpts {
        let p = self.prefs(repo);
        work::WriteOpts {
            move_status: p.move_status.unwrap_or(self.move_status),
            tick: p.tick.unwrap_or(self.tick),
            comment: p.comment.unwrap_or(self.comment),
            pr: p.pr,
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing (pure)
// ---------------------------------------------------------------------------

fn s(v: &Value, path: &str) -> String {
    match v.pointer(path) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A number that may come as a JSON number or a string ("1508369194377").
fn num(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(x) => x.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

/// ClickUp's error answer (`{"err": "…", "ECODE": "…"}`) as one sentence.
pub fn api_error(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let err = s(&v, "/err");
    let code = s(&v, "/ECODE");
    let token_gone = [
        "OAUTH_017",
        "OAUTH_019",
        "OAUTH_021",
        "OAUTH_025",
        "OAUTH_077",
    ];
    if status == 401 || token_gone.contains(&code.as_str()) {
        return "ClickUp rejected the token — check it, or create a new one".into();
    }
    if status == 429 {
        return "ClickUp's rate limit was hit — try again in a minute".into();
    }
    match (err.is_empty(), code.is_empty()) {
        (false, false) => format!("ClickUp: {err} ({code})"),
        (false, true) => format!("ClickUp: {err}"),
        _ => format!("ClickUp: HTTP {status}"),
    }
}

pub fn parse_user(v: &Value) -> Result<User, String> {
    let u = v.get("user").ok_or("ClickUp sent no user")?;
    Ok(User {
        id: num(u.get("id")).unwrap_or(0) as u64,
        name: s(u, "/username"),
        email: s(u, "/email"),
    })
}

pub fn parse_teams(v: &Value) -> Vec<Team> {
    v.get("teams")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|t| Team {
                    id: s(t, "/id"),
                    name: s(t, "/name"),
                })
                .filter(|t| !t.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_status(v: &Value) -> Status {
    Status {
        name: s(v, "/status"),
        color: s(v, "/color"),
        kind: s(v, "/type"),
        order: num(v.get("orderindex")).unwrap_or(0),
    }
}

pub fn parse_statuses(v: &Value) -> Vec<Status> {
    let mut out: Vec<Status> = v
        .get("statuses")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(parse_status).collect())
        .unwrap_or_default();
    out.sort_by_key(|s| s.order);
    out
}

fn place(v: &Value, key: &str) -> Place {
    Place {
        id: s(v, &format!("/{key}/id")),
        name: s(v, &format!("/{key}/name")),
        ..Default::default()
    }
}

/// `assignees[] { id, username, initials, color, profilePicture }` (or plain names).
pub fn parse_assignees(v: Option<&Value>) -> Vec<Assignee> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|u| match u {
            Value::String(name) => Assignee {
                name: name.clone(),
                ..Default::default()
            },
            _ => Assignee {
                id: num(u.get("id")).unwrap_or(0).max(0) as u64,
                name: s(u, "/username"),
                initials: s(u, "/initials"),
                color: s(u, "/color"),
            },
        })
        .filter(|a| !a.name.trim().is_empty())
        .collect()
}

/// `tags[] { name, tag_fg, tag_bg, creator }` (or plain names).
pub fn parse_tags(v: Option<&Value>) -> Vec<Tag> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|t| match t {
            Value::String(name) => Tag {
                name: name.clone(),
                ..Default::default()
            },
            _ => Tag {
                name: s(t, "/name"),
                fg: s(t, "/tag_fg"),
                bg: s(t, "/tag_bg"),
            },
        })
        .filter(|t| !t.name.trim().is_empty())
        .collect()
}

pub fn parse_task(v: &Value) -> Task {
    let (priority, priority_label) = match v.get("priority") {
        Some(p @ Value::Object(_)) => {
            let label = s(p, "/priority");
            let id = num(p.get("id")).unwrap_or(0) as u8;
            let id = if id > 0 {
                id
            } else {
                match label.as_str() {
                    "urgent" => 1,
                    "high" => 2,
                    "normal" => 3,
                    "low" => 4,
                    _ => 0,
                }
            };
            (id, label)
        }
        Some(Value::Number(n)) => (n.as_u64().unwrap_or(0) as u8, String::new()),
        _ => (0, String::new()),
    };
    let priority_label = match (priority, priority_label.is_empty()) {
        (_, false) => priority_label,
        (1, true) => "urgent".into(),
        (2, true) => "high".into(),
        (3, true) => "normal".into(),
        (4, true) => "low".into(),
        _ => String::new(),
    };
    Task {
        id: s(v, "/id"),
        custom_id: v
            .get("custom_id")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(String::from),
        name: s(v, "/name"),
        status: v.get("status").map(parse_status).unwrap_or_default(),
        priority,
        priority_label,
        assignees: parse_assignees(v.get("assignees")),
        tags: parse_tags(v.get("tags")),
        due: num(v.get("due_date")),
        updated: num(v.get("date_updated")),
        created: num(v.get("date_created")),
        url: s(v, "/url"),
        list: place(v, "list"),
        folder: place(v, "folder"),
        space: s(v, "/space/id"),
        team: s(v, "/team_id"),
        parent: v
            .get("parent")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .map(String::from),
    }
}

/// `GET /team/{id}/task`: the tasks and whether this was the last page.
pub fn parse_tasks(v: &Value) -> (Vec<Task>, bool) {
    let tasks: Vec<Task> = v
        .get("tasks")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(parse_task).collect())
        .unwrap_or_default();
    let last = v
        .get("last_page")
        .and_then(Value::as_bool)
        .unwrap_or(tasks.len() < 100);
    (tasks, last)
}

/// Checklist items in order, nested ones right after their parent. `children` may hold the
/// child items themselves or only their ids (then they are in `items` with a `parent`).
fn parse_checklist(v: &Value) -> Checklist {
    let id = s(v, "/id");
    let mut items: Vec<CheckItem> = Vec::new();
    fn walk(
        list: &str,
        arr: &[Value],
        depth: u8,
        seen: &mut HashSet<String>,
        out: &mut Vec<CheckItem>,
    ) {
        let mut sorted: Vec<&Value> = arr.iter().filter(|x| x.is_object()).collect();
        sorted.sort_by_key(|x| num(x.get("orderindex")).unwrap_or(0));
        for it in sorted {
            let id = s(it, "/id");
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            out.push(CheckItem {
                checklist: list.to_string(),
                id,
                name: s(it, "/name"),
                resolved: it.get("resolved").and_then(Value::as_bool).unwrap_or(false),
                depth,
            });
            if let Some(ch) = it.get("children").and_then(Value::as_array) {
                walk(list, ch, depth.saturating_add(1), seen, out);
            }
        }
    }
    let arr = v
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut seen = HashSet::new();
    // top-level items first (no parent), their object children inline
    let top: Vec<Value> = arr
        .iter()
        .filter(|x| x.get("parent").is_none_or(Value::is_null))
        .cloned()
        .collect();
    walk(&id, &top, 0, &mut seen, &mut items);
    // children given by id only: put them after their parent
    let mut rest: Vec<Value> = arr
        .iter()
        .filter(|x| !seen.contains(&s(x, "/id")))
        .cloned()
        .collect();
    rest.sort_by_key(|x| num(x.get("orderindex")).unwrap_or(0));
    for it in rest {
        let parent = s(&it, "/parent");
        let item = CheckItem {
            checklist: id.clone(),
            id: s(&it, "/id"),
            name: s(&it, "/name"),
            resolved: it.get("resolved").and_then(Value::as_bool).unwrap_or(false),
            depth: 0,
        };
        if item.id.is_empty() || !seen.insert(item.id.clone()) {
            continue;
        }
        match items.iter().rposition(|x| x.id == parent) {
            Some(pi) => {
                let depth = items[pi].depth.saturating_add(1);
                // after the parent and its earlier children
                let mut at = pi + 1;
                while at < items.len() && items[at].depth >= depth {
                    at += 1;
                }
                items.insert(at, CheckItem { depth, ..item });
            }
            None => items.push(item),
        }
    }
    Checklist {
        id,
        name: s(v, "/name"),
        items,
    }
}

/// `GET /task/{id}?include_subtasks=true&include_markdown_description=true`.
pub fn parse_detail(v: &Value) -> Result<Detail, String> {
    if v.get("id").is_none() {
        return Err("ClickUp sent no task".into());
    }
    let markdown = ["/markdown_description", "/text_content", "/description"]
        .iter()
        .map(|p| s(v, p))
        .find(|t| !t.trim().is_empty())
        .unwrap_or_default();
    let mut checklists: Vec<Checklist> = v
        .get("checklists")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(parse_checklist).collect())
        .unwrap_or_default();
    checklists.retain(|c| !c.id.is_empty());
    Ok(Detail {
        task: parse_task(v),
        markdown,
        checklists,
        subtasks: v
            .get("subtasks")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(parse_task).collect())
            .unwrap_or_default(),
        comments: Vec::new(),
    })
}

/// `GET /task/{id}/comment` — newest first.
pub fn parse_comments(v: &Value) -> Vec<Comment> {
    let mut c: Vec<Comment> = v
        .get("comments")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|c| Comment {
                    author: s(c, "/user/username"),
                    initials: s(c, "/user/initials"),
                    color: s(c, "/user/color"),
                    text: s(c, "/comment_text"),
                    date: num(c.get("date")),
                })
                .filter(|c| !c.text.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    c.sort_by_key(|c| std::cmp::Reverse(c.date.unwrap_or(0)));
    c
}

pub fn parse_spaces(v: &Value) -> Vec<Space> {
    v.get("spaces")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|x| Space {
                    id: s(x, "/id"),
                    name: s(x, "/name"),
                })
                .filter(|x| !x.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Folders of `GET /space/{id}/folder` that came without their lists: (id, name).
pub fn folders_without_lists(folders: &Value) -> Vec<(String, String)> {
    folders
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| {
            f.get("lists")
                .and_then(Value::as_array)
                .is_none_or(|l| !l.iter().any(|x| x.get("id").is_some()))
        })
        .map(|f| (s(f, "/id"), s(f, "/name")))
        .filter(|(id, _)| !id.is_empty())
        .collect()
}

/// The lists of a space: those in its folders (`GET /space/{id}/folder`, shown "Folder / List")
/// and the folderless ones (`GET /space/{id}/list`).
pub fn parse_lists(folders: &Value, folderless: &Value) -> Vec<Place> {
    let mut out = Vec::new();
    for f in folders
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let fname = s(f, "/name");
        let fid = s(f, "/id");
        for l in f
            .get("lists")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = s(l, "/id");
            if !id.is_empty() {
                out.push(Place {
                    id,
                    name: format!("{fname} / {}", s(l, "/name")),
                    folder_id: fid.clone(),
                    folder: fname.clone(),
                });
            }
        }
    }
    for l in folderless
        .get("lists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = s(l, "/id");
        if !id.is_empty() {
            out.push(Place {
                id,
                name: s(l, "/name"),
                ..Default::default()
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// Percent-encoding for a query key or value (everything but unreserved characters).
pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What the task list asks the server for (status and text are filtered here, they vary).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Query {
    pub team: String,
    /// Only tasks assigned to this user.
    pub assignee: Option<u64>,
    pub space: Option<String>,
    pub list: Option<String>,
    /// A folder picked without a list: its lists.
    pub lists: Vec<String>,
    pub include_closed: bool,
}

/// `GET /team/{team}/task?…` for one page.
pub fn tasks_path(q: &Query, page: u32) -> String {
    let mut p = vec![
        format!("page={page}"),
        "order_by=updated".to_string(),
        "subtasks=true".to_string(),
    ];
    if q.include_closed {
        p.push("include_closed=true".into());
    }
    if let Some(a) = q.assignee {
        p.push(format!("{}={a}", enc("assignees[]")));
    }
    if let Some(sp) = &q.space {
        p.push(format!("{}={}", enc("space_ids[]"), enc(sp)));
    }
    if let Some(l) = &q.list {
        p.push(format!("{}={}", enc("list_ids[]"), enc(l)));
    } else {
        for l in &q.lists {
            p.push(format!("{}={}", enc("list_ids[]"), enc(l)));
        }
    }
    format!("/team/{}/task?{}", enc(&q.team), p.join("&"))
}

pub fn task_path(id: &str) -> String {
    format!(
        "/task/{}?include_subtasks=true&include_markdown_description=true",
        enc(id)
    )
}

pub fn comments_path(id: &str) -> String {
    format!("/task/{}/comment", enc(id))
}

pub fn task_url(id: &str) -> String {
    format!("https://app.clickup.com/t/{id}")
}

pub fn custom_url(team: &str, custom: &str) -> String {
    format!("https://app.clickup.com/t/{team}/{custom}")
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .user_agent("FoxLayers")
        .build()
        .into()
}

/// Seconds to wait after a 429: until `X-RateLimit-Reset` (unix seconds), else a back-off.
pub fn retry_after(reset: Option<&str>, now: i64, attempt: u32) -> u64 {
    let fallback = 2u64.pow(attempt.min(5)).clamp(2, 30);
    match reset.and_then(|r| r.trim().parse::<i64>().ok()) {
        Some(at) if at > now => ((at - now) as u64).clamp(1, 65),
        _ => fallback,
    }
}

/// One REST call (on a background thread): waits and tries again (twice) on a 429.
pub fn request(token: &str, call: &Call) -> Result<Value, String> {
    let url = format!("{API}{}", call.path);
    let a = agent();
    for attempt in 0..3 {
        let res = match call.method {
            "PUT" | "POST" => {
                let req = if call.method == "PUT" {
                    a.put(&url)
                } else {
                    a.post(&url)
                }
                .header("Authorization", token.trim())
                .header("Content-Type", "application/json");
                req.send_json(call.body.clone().unwrap_or(json!({})))
            }
            _ => a.get(&url).header("Authorization", token.trim()).call(),
        };
        let mut r = res.map_err(|e| format!("Network error: {e}"))?;
        let status = r.status().as_u16();
        let reset = r
            .headers()
            .get("x-ratelimit-reset")
            .and_then(|h| h.to_str().ok())
            .map(String::from);
        let body = r
            .body_mut()
            .with_config()
            .limit(16 << 20)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        if status == 429 && attempt < 2 {
            let wait = retry_after(reset.as_deref(), chrono::Utc::now().timestamp(), attempt);
            std::thread::sleep(Duration::from_secs(wait));
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(api_error(status, &body));
        }
        return Ok(serde_json::from_str(&body).unwrap_or(Value::Null));
    }
    Err(api_error(429, ""))
}

fn get(token: &str, path: &str) -> Result<Value, String> {
    request(token, &Call::get(path))
}

/// Every page of the task list (≤ `MAX_PAGES` × 100).
fn load_tasks(token: &str, q: &Query) -> Result<Vec<Task>, String> {
    let mut all = Vec::new();
    for page in 0..MAX_PAGES {
        let (tasks, last) = parse_tasks(&get(token, &tasks_path(q, page))?);
        all.extend(tasks);
        if last {
            break;
        }
    }
    Ok(all)
}

/// A task with its comments.
fn load_detail(token: &str, id: &str) -> Result<Detail, String> {
    let mut d = parse_detail(&get(token, &task_path(id))?)?;
    // comments are extra: the task still shows without them
    if let Ok(c) = get(token, &comments_path(id)) {
        d.comments = parse_comments(&c);
    }
    Ok(d)
}

/// Every list of a space (folders without their lists in the answer: read one by one, ≤ 20).
fn load_lists(token: &str, space: &str) -> Result<Vec<Place>, String> {
    let f = get(token, &format!("/space/{}/folder", enc(space)))?;
    let l = get(token, &format!("/space/{}/list", enc(space)))?;
    let mut out = parse_lists(&f, &l);
    for (id, name) in folders_without_lists(&f).into_iter().take(20) {
        if let Ok(v) = get(token, &format!("/folder/{}/list", enc(&id))) {
            out.extend(parse_lists(&Value::Null, &v).into_iter().map(|p| Place {
                id: p.id,
                name: format!("{name} / {}", p.name),
                folder_id: id.clone(),
                folder: name.clone(),
            }));
        }
    }
    Ok(out)
}

fn load_statuses(token: &str, list: &str) -> Result<Vec<Status>, String> {
    Ok(parse_statuses(&get(
        token,
        &format!("/list/{}", enc(list)),
    )?))
}

/// A repository's branches for the start bar (libgit2, read only; on a thread).
pub fn read_branches(repo: &std::path::Path) -> Result<work::Branches, String> {
    let r = git2::Repository::open(repo).map_err(|e| e.message().to_string())?;
    let mut b = work::Branches::default();
    for item in r.branches(None).map_err(|e| e.message().to_string())? {
        let Ok((br, kind)) = item else {
            continue;
        };
        let Ok(Some(name)) = br.name() else {
            continue;
        };
        match kind {
            git2::BranchType::Local => b.local.push(name.to_string()),
            git2::BranchType::Remote if !name.ends_with("/HEAD") => b.remote.push(name.to_string()),
            git2::BranchType::Remote => {}
        }
    }
    b.local.sort();
    b.remote.sort();
    b.current = r
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(String::from));
    // the remote's default branch: origin/HEAD → refs/remotes/origin/main
    let remote = r
        .remotes()
        .ok()
        .and_then(|rs| {
            let names: Vec<String> = rs.iter().flatten().flatten().map(String::from).collect();
            names
                .iter()
                .find(|n| *n == "origin")
                .or(names.first())
                .cloned()
        })
        .unwrap_or_else(|| "origin".into());
    b.default = r
        .find_reference(&format!("refs/remotes/{remote}/HEAD"))
        .ok()
        .and_then(|h| h.symbolic_target().ok().flatten().map(String::from))
        .and_then(|t| {
            t.strip_prefix(&format!("refs/remotes/{remote}/"))
                .map(String::from)
        })
        .or_else(|| {
            ["main", "master"]
                .into_iter()
                .find(|n| b.local.iter().any(|l| l == n))
                .map(String::from)
        });
    Ok(b)
}

/// Files changed in an agent's copy since it left `base` (committed or not, new ones too).
pub fn changed_files(worktree: &std::path::Path, base: &str) -> Option<usize> {
    let r = git2::Repository::open(worktree).ok()?;
    let head = r.head().ok()?.peel_to_commit().ok()?.id();
    let base = r.revparse_single(base).ok()?.peel_to_commit().ok()?.id();
    let mb = r.merge_base(head, base).unwrap_or(base);
    let tree = r.find_commit(mb).ok()?.tree().ok()?;
    let mut o = git2::DiffOptions::new();
    o.include_untracked(true).recurse_untracked_dirs(true);
    let d = r
        .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut o))
        .ok()?;
    Some(d.deltas().len())
}

// ---------------------------------------------------------------------------
// Keychain + what History needs while connected
// ---------------------------------------------------------------------------

fn save_token(token: &str) -> Result<(), String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER)
        .and_then(|e| e.set_password(token))
        .map_err(|e| e.to_string())
}

fn load_token() -> Option<String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER)
        .and_then(|e| e.get_password())
        .ok()
}

fn delete_token() {
    if let Ok(e) = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_USER) {
        let _ = e.delete_credential();
    }
}

/// While connected: the workspace, custom-id prefixes and task ids seen (for History links).
#[derive(Clone, Default)]
struct Known {
    team: String,
    prefixes: Vec<String>,
    ids: HashSet<String>,
}

static KNOWN: RwLock<Option<Known>> = RwLock::new(None);

fn set_known(k: Option<Known>) {
    if let Ok(mut w) = KNOWN.write() {
        *w = k;
    }
}

/// A ClickUp task mentioned in a commit message or branch name.
#[derive(Clone, Debug, PartialEq)]
pub struct Mention {
    pub label: String,
    pub url: String,
}

/// ClickUp references in `text`: `CU-<id>` (ClickUp's GitHub style, any task), custom ids with
/// a known prefix (`DEV-12`), and `#<id>` only for task ids FoxLayers has seen (so `#12` issue
/// numbers and colours stay alone). Each once, in order.
pub fn find_ids(
    text: &str,
    team: &str,
    prefixes: &[String],
    ids: &HashSet<String>,
) -> Vec<Mention> {
    let mut out: Vec<Mention> = Vec::new();
    let mut add = |label: String, url: String| {
        if !out.iter().any(|m| m.url == url) {
            out.push(Mention { label, url });
        }
    };
    let b = text.as_bytes();
    let boundary = |i: usize| i == 0 || !b[i - 1].is_ascii_alphanumeric();
    let mut i = 0;
    while i < b.len() {
        // #<id>
        if b[i] == b'#' && boundary(i) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_alphanumeric() {
                j += 1;
            }
            let id = text[i + 1..j].to_ascii_lowercase();
            if j > i + 1 && ids.contains(&id) {
                add(format!("#{id}"), task_url(&id));
            }
            i = j.max(i + 1);
            continue;
        }
        if !(b[i].is_ascii_alphabetic() && boundary(i)) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_alphanumeric() {
            j += 1;
        }
        if j + 1 < b.len() && (b[j] == b'-' || b[j] == b'_') && b[j + 1].is_ascii_alphanumeric() {
            let mut k = j + 1;
            while k < b.len() && b[k].is_ascii_alphanumeric() {
                k += 1;
            }
            let word = &text[i..j];
            let rest = &text[j + 1..k];
            let digits = rest.bytes().all(|c| c.is_ascii_digit());
            let custom = digits
                && b[j] == b'-'
                && !rest.starts_with('0')
                && prefixes.iter().any(|p| p.eq_ignore_ascii_case(word));
            if custom && !team.is_empty() {
                let key = format!("{}-{rest}", word.to_ascii_uppercase());
                add(key.clone(), custom_url(team, &key));
                i = k;
                continue;
            }
            if word.eq_ignore_ascii_case("cu")
                && (5..=12).contains(&rest.len())
                && rest.bytes().any(|c| c.is_ascii_digit())
            {
                let id = rest.to_ascii_lowercase();
                add(format!("CU-{id}"), task_url(&id));
                i = k;
                continue;
            }
        }
        i = j.max(i + 1);
    }
    out
}

/// Under a commit message in History: links to the ClickUp tasks it mentions.
pub fn task_links(ui: &mut egui::Ui, text: &str) {
    let Some(k) = KNOWN.read().ok().and_then(|k| k.clone()) else {
        return;
    };
    let found = find_ids(text, &k.team, &k.prefixes, &k.ids);
    if found.is_empty() {
        return;
    }
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("ClickUp").small().color(p.faint));
        for m in found {
            if ui
                .link(RichText::new(format!("{} ↗", m.label)).small())
                .on_hover_text("Open the task in ClickUp")
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(m.url));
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

impl<T> Load<T> {
    fn done(&self) -> Option<&T> {
        match self {
            Load::Done(v) => Some(v),
            _ => None,
        }
    }
}

fn load<T>(r: Result<T, String>) -> Load<T> {
    match r {
        Ok(v) => Load::Done(v),
        Err(e) => Load::Failed(e),
    }
}

/// Ticked tasks being read in full before their chats start.
struct Preparing {
    one_by_one: bool,
    kind: AgentKind,
    model: String,
    /// (task, repository) in the order they start.
    tasks: Vec<(Task, PathBuf)>,
    /// Add them to this chat (as its next steps) instead of starting chats.
    add_to: Option<u64>,
}

enum Msg {
    Connected(String, Result<(User, Vec<Team>), String>),
    Tasks(Query, Result<Vec<Task>, String>),
    /// A project's open tasks, counted for the sidebar (`project_count`).
    Count(PathBuf, Result<Vec<Task>, String>),
    Detail(String, Result<Box<Detail>, String>),
    Statuses(String, Result<Vec<Status>, String>),
    Spaces(String, Result<Vec<Space>, String>),
    Lists(String, Result<Vec<Place>, String>),
    /// Details + list statuses for a start; then the start itself.
    Prepared(
        Vec<(String, Result<Box<Detail>, String>)>,
        Vec<(String, Result<Vec<Status>, String>)>,
    ),
    /// Write-back results: the chat, and its lines (text, ok).
    Wrote(u64, Vec<(String, bool)>),
    Branches(PathBuf, Result<work::Branches, String>),
    /// A read of the watched Lists, started at (Unix ms).
    Watched(Result<Vec<Task>, String>, i64),
}

/// What the ClickUp page asks the app to do.
pub enum Event {
    /// ✨ Ask an agent on one task: the New chat dialog, prefilled.
    AskAgent {
        repo: PathBuf,
        prompt: String,
        branch: String,
        link: Link,
    },
    /// Open the agent chat that works on a task (its row's chip, the task page's banner).
    OpenChat { repo: PathBuf, chat: u64 },
    /// Add tasks to an agent chat that's already there: they're sent as its next steps.
    AddToChat { chat: u64, tasks: Vec<Prepared> },
    /// Start ticked tasks now: one chat with steps, or a chat per task (all in `repo`).
    Start {
        repo: PathBuf,
        /// The branch the chats start from ("" = the project's current branch).
        base: String,
        kind: AgentKind,
        model: String,
        one_by_one: bool,
        tasks: Vec<Prepared>,
        /// Open a pull request when done (one by one: after the last step; else per chat).
        pr: Option<work::PrChoice>,
        /// "Work right on [base]": the commits go onto `base` when done.
        direct: bool,
        /// Merge into a branch when done (never with `pr`).
        merge: Option<work::MergeChoice>,
    },
}

/// What the start bar says for a project's chats (`ClickUp::branch_choices`).
struct Finish {
    start: String,
    direct: bool,
    pr: Option<work::PrChoice>,
    merge: Option<work::MergeChoice>,
}

/// An agent chat that has a task (`Agents::clickup_activity`): what the task's row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct InChat {
    pub repo: PathBuf,
    pub chat: u64,
    /// The chat's title.
    pub title: String,
    pub state: ChatState,
}

/// What a chat is doing with one of its tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatState {
    /// Its turn is running.
    Working,
    /// Waiting for its turn in a one-by-one chat: (its place, of how many).
    Queued(usize, usize),
    /// The chat waits for you (a question, an error, it stopped).
    NeedsYou,
    /// Finished with changes: review, merge or open a pull request.
    Review,
    /// Its turn went well; the chat goes on with others or waits to be merged.
    Done,
}

impl ChatState {
    /// The row's chip.
    pub fn label(self) -> String {
        match self {
            ChatState::Working => "Agent working".into(),
            ChatState::Queued(i, n) => format!("Queued · {i} of {n}"),
            ChatState::NeedsYou => "Needs you".into(),
            ChatState::Review => "Ready for review".into(),
            ChatState::Done => "Done in chat".into(),
        }
    }
}

/// What an agent chat linked to ClickUp tasks reports (from `agents::tasklinks`).
#[derive(Clone, Debug, PartialEq)]
pub enum ChatEvent {
    /// The task's turn started (move it to `link.status_to`).
    Started { chat: u64, link: Link },
    /// A turn for the task ended well: tick what the agent says it finished; without a pull
    /// request to wait for, the done status and the comment (once — `work::on_finished`).
    Finished {
        chat: u64,
        link: Link,
        /// What the agent said in that turn.
        text: String,
        after: work::AfterDone,
        worktree: PathBuf,
        base: String,
        branch: String,
        agent: String,
    },
    /// A pull request was opened for the chat's branch: its link, and the done status when the
    /// start asked for the PR (`work::on_pr`).
    PrOpened {
        chat: u64,
        link: Link,
        url: String,
        after: work::AfterDone,
    },
}

/// The agents the start bar offers (from the app every frame).
pub struct AgentChoice {
    pub installed: Vec<(AgentKind, bool)>,
    pub last_kind: AgentKind,
    pub last_models: Vec<(AgentKind, String)>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StatusFilter {
    /// Not done / closed.
    Open,
    All,
    Named(String),
}

/// The task list's filters — one set per project's Tasks page (`Config::filters`) and one for
/// Inbox / Home.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Filter {
    pub mine: bool,
    pub space: Option<String>,
    /// A folder of the space (its lists; `list` narrows further).
    pub folder: Option<String>,
    pub list: Option<String>,
    pub status: StatusFilter,
    #[serde(skip)]
    pub search: String,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            mine: true,
            space: None,
            folder: None,
            list: None,
            status: StatusFilter::Open,
            search: String::new(),
        }
    }
}

/// One of the start bar's write-back checkboxes.
#[derive(Clone, Copy)]
enum Write {
    Move,
    Tick,
    Comment,
}

/// The start bar's choices.
#[derive(Default)]
struct Bar {
    /// Agent and model while the ticked tasks have no project yet (else `ProjectPrefs::agent`).
    kind: Option<AgentKind>,
    model: Option<String>,
    /// Remember the repository for the whole space (the "which project?" question).
    whole_space: bool,
    /// Its height last frame (the list leaves room for it).
    height: f32,
}

pub struct ClickUp {
    token: Option<String>,
    /// Saved: `Saved::clickup`.
    pub cfg: Config,
    me: Load<User>,
    teams: Load<Vec<Team>>,
    spaces: HashMap<String, Load<Vec<Space>>>,
    lists: HashMap<String, Load<Vec<Place>>>,
    statuses: HashMap<String, Load<Vec<Status>>>,
    /// Branches of the projects ticked tasks go to (start from / pull request into), when read.
    branches: HashMap<PathBuf, (Instant, Load<work::Branches>)>,
    tasks: Option<(Query, Instant, Load<Vec<Task>>)>,
    details: HashMap<String, Load<Detail>>,
    pub filter: Filter,
    /// Only the tasks of this project's Lists (a project's Tasks page); None = all.
    pub project: Option<PathBuf>,
    /// Ticked task ids, in the order they were ticked (= the order "one by one" runs them).
    ticked: Vec<String>,
    selected: Option<String>,
    /// Ticks and the open task of the other pages (key as in `Config::filters`), kept for the
    /// session while another page shows.
    parked: HashMap<String, (Vec<String>, Option<String>)>,
    /// Group headers folded / unfolded by hand this session (`page::fold_key` → folded); the
    /// rest follow `Group::finished` (done / closed groups start folded).
    folds: HashMap<String, bool>,
    bar: Bar,
    preparing: Option<Preparing>,
    /// The chat the start bar can add ticked tasks to — (chat, title, repository): the shown
    /// project's last chat, set every frame by the app (`set_chat_target`).
    chat_target: Option<(u64, String, PathBuf)>,
    /// Repository for ✨ Ask an agent in the detail, and the task it was picked for.
    repo: Option<PathBuf>,
    repo_for_task: Option<String>,
    token_input: String,
    note: Option<(String, bool)>,
    events: Vec<Event>,
    /// Lines for agent chats: (chat, text).
    chat_notes: Vec<(u64, String)>,
    /// Settings: space / list / repository of the "add a mapping" row.
    new_map: (Option<String>, Option<String>, Option<PathBuf>),
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: Option<egui::Context>,
    /// Tasks agent chats are working on (`Agents::clickup_activity`, set every frame through
    /// `set_in_chat`): their rows say so and they can't be ticked again.
    in_chat: HashMap<String, InChat>,
    /// The watched Lists' last read (started), and whether one is under way.
    watch_at: Option<Instant>,
    watch_busy: bool,
    /// Watched Lists raised alerts since the app last asked (`take_new_work` → a sound).
    new_work: bool,
    /// Dev only: made-up data, no network.
    demo: bool,
    /// Dev only: Settings scrolls to the ClickUp section once.
    #[cfg(debug_assertions)]
    demo_scroll: bool,
    copied: Option<Instant>,
    /// Open tasks per project for the sidebar's Tasks row: when read, how many (None = being
    /// read the first time).
    counts: HashMap<PathBuf, (Instant, Option<usize>)>,
}

impl Default for ClickUp {
    fn default() -> Self {
        let (tx, rx) = channel();
        ClickUp {
            token: None,
            cfg: Config::default(),
            me: Load::Idle,
            teams: Load::Idle,
            spaces: HashMap::new(),
            lists: HashMap::new(),
            statuses: HashMap::new(),
            branches: HashMap::new(),
            tasks: None,
            details: HashMap::new(),
            filter: Filter::default(),
            project: None,
            ticked: Vec::new(),
            selected: None,
            parked: HashMap::new(),
            in_chat: HashMap::new(),
            watch_at: None,
            watch_busy: false,
            new_work: false,
            folds: HashMap::new(),
            bar: Bar::default(),
            preparing: None,
            chat_target: None,
            repo: None,
            repo_for_task: None,
            token_input: String::new(),
            note: None,
            events: Vec::new(),
            chat_notes: Vec::new(),
            new_map: (None, None, None),
            tx,
            rx,
            ctx: None,
            demo: false,
            #[cfg(debug_assertions)]
            demo_scroll: false,
            copied: None,
            counts: HashMap::new(),
        }
    }
}

impl ClickUp {
    /// Whether watched Lists brought new work since the last call (Settings → Notifications'
    /// "New work came in" sound).
    pub fn take_new_work(&mut self) -> bool {
        std::mem::take(&mut self.new_work)
    }

    /// The page key of a project ("" = Inbox / Home).
    fn page_key(project: Option<&std::path::Path>) -> String {
        project.map(|p| p.display().to_string()).unwrap_or_default()
    }

    /// Show the list for `project` (a project's Tasks page) or for every project (None): each
    /// page keeps its own filters (saved) and its own ticks / open task (this session).
    pub fn set_project(&mut self, project: Option<PathBuf>) {
        if self.project == project {
            return;
        }
        let old = Self::page_key(self.project.as_deref());
        self.cfg.set_filter(&old, self.filter.clone());
        self.parked.insert(
            old,
            (std::mem::take(&mut self.ticked), self.selected.take()),
        );
        let new = Self::page_key(project.as_deref());
        self.filter = match (self.cfg.filter_for(&new), &project) {
            (Some(f), _) => f.clone(),
            (None, Some(p)) => self.cfg.default_filter(p),
            (None, None) => Filter::default(),
        };
        let (ticked, selected) = self.parked.remove(&new).unwrap_or_default();
        self.ticked = ticked;
        self.selected = selected;
        self.project = project;
    }

    /// What to save: the config with the shown page's filters written in.
    pub fn config_to_save(&self) -> Config {
        let mut c = self.cfg.clone();
        c.set_filter(
            &Self::page_key(self.project.as_deref()),
            self.filter.clone(),
        );
        c
    }

    /// Start-up with the saved settings (the token is read from the keychain only if an account
    /// was connected).
    pub fn new(ctx: &egui::Context, cfg: Config) -> Self {
        let mut c = ClickUp {
            cfg,
            ctx: Some(ctx.clone()),
            ..Default::default()
        };
        if c.cfg.account.is_some() {
            c.token = load_token();
            match c.token.clone() {
                Some(t) => c.validate(t),
                None => c.cfg.account = None,
            }
        }
        c
    }

    pub fn connected(&self) -> bool {
        self.token.is_some() || self.demo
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

    fn validate(&mut self, token: String) {
        self.me = Load::Busy;
        self.spawn(move || {
            let r = get(&token, "/user").and_then(|u| {
                let user = parse_user(&u)?;
                let teams = parse_teams(&get(&token, "/team")?);
                Ok((user, teams))
            });
            Msg::Connected(token, r)
        });
    }

    /// Check a token typed in Settings / the page, and keep it if ClickUp accepts it.
    fn connect(&mut self, token: String) {
        let token = token.trim().to_string();
        if token.is_empty() {
            self.note = Some(("Paste a personal API token first".into(), false));
            return;
        }
        self.note = Some(("Checking the token…".into(), true));
        self.validate(token);
    }

    pub fn disconnect(&mut self) {
        delete_token();
        self.token = None;
        self.cfg.account = None;
        self.me = Load::Idle;
        self.teams = Load::Idle;
        self.tasks = None;
        self.details.clear();
        self.spaces.clear();
        self.lists.clear();
        self.statuses.clear();
        self.ticked.clear();
        self.selected = None;
        self.note = Some((
            "Disconnected — the token was removed from the keychain".into(),
            true,
        ));
        set_known(None);
    }

    /// The workspace in use: the saved one if it's still there, else the first.
    fn team(&self) -> Option<Team> {
        let teams = self.teams.done()?;
        teams
            .iter()
            .find(|t| Some(&t.id) == self.cfg.team.as_ref())
            .or_else(|| teams.first())
            .cloned()
    }

    fn query(&self) -> Option<Query> {
        let team = self.team()?;
        let me = self.me.done().map(|u| u.id);
        Some(Query {
            team: team.id,
            assignee: if self.filter.mine { me } else { None },
            space: self.filter.space.clone(),
            list: self.filter.list.clone(),
            lists: match (&self.filter.list, &self.filter.folder) {
                (None, Some(f)) => self.folder_lists(f).into_iter().map(|l| l.id).collect(),
                _ => Vec::new(),
            },
            include_closed: self.filter.status != StatusFilter::Open,
        })
    }

    /// The lists of a folder of the picked space (as read).
    fn folder_lists(&self, folder: &str) -> Vec<Place> {
        self.filter
            .space
            .as_ref()
            .and_then(|s| self.lists.get(s))
            .and_then(Load::done)
            .map(|ls| {
                ls.iter()
                    .filter(|l| l.folder_id == folder)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn load_list(&mut self, q: Query) {
        let Some(token) = self.token.clone() else {
            return;
        };
        self.tasks = Some((q.clone(), Instant::now(), Load::Busy));
        self.spawn(move || {
            let r = load_tasks(&token, &q);
            Msg::Tasks(q, r)
        });
    }

    fn load_detail(&mut self, id: &str) {
        let Some(token) = self.token.clone() else {
            return;
        };
        self.details.insert(id.to_string(), Load::Busy);
        let id = id.to_string();
        self.spawn(move || {
            let r = load_detail(&token, &id).map(Box::new);
            Msg::Detail(id, r)
        });
    }

    fn want_statuses(&mut self, list: &str) {
        if list.is_empty() || self.statuses.contains_key(list) || self.demo {
            return;
        }
        let Some(token) = self.token.clone() else {
            return;
        };
        self.statuses.insert(list.to_string(), Load::Busy);
        let list = list.to_string();
        self.spawn(move || {
            let r = load_statuses(&token, &list);
            Msg::Statuses(list, r)
        });
    }

    fn want_spaces(&mut self, team: &str) {
        if team.is_empty() || self.spaces.contains_key(team) || self.demo {
            return;
        }
        let Some(token) = self.token.clone() else {
            return;
        };
        self.spaces.insert(team.to_string(), Load::Busy);
        let team = team.to_string();
        self.spawn(move || {
            let r = get(&token, &format!("/team/{}/space", enc(&team))).map(|v| parse_spaces(&v));
            Msg::Spaces(team, r)
        });
    }

    fn want_lists(&mut self, space: &str) {
        if space.is_empty() || self.lists.contains_key(space) || self.demo {
            return;
        }
        let Some(token) = self.token.clone() else {
            return;
        };
        self.lists.insert(space.to_string(), Load::Busy);
        let space = space.to_string();
        self.spawn(move || {
            let r = load_lists(&token, &space);
            Msg::Lists(space, r)
        });
    }

    /// A project's branches for the start bar (read again after a minute).
    fn want_branches(&mut self, repo: &std::path::Path) {
        if self.demo {
            return;
        }
        let fresh = self.branches.get(repo).is_some_and(|(at, l)| {
            matches!(l, Load::Busy) || at.elapsed() < Duration::from_secs(60)
        });
        if fresh {
            return;
        }
        // keep what's shown while it's read again
        let keep = match self.branches.remove(repo) {
            Some((_, Load::Done(b))) => Load::Done(b),
            _ => Load::Busy,
        };
        self.branches
            .insert(repo.to_path_buf(), (Instant::now(), keep));
        let repo = repo.to_path_buf();
        self.spawn(move || {
            let r = read_branches(&repo);
            Msg::Branches(repo, r)
        });
    }

    /// Keep History's links up to date with what's loaded.
    fn refresh_known(&self) {
        let Some(team) = self.team() else {
            return;
        };
        let mut k = Known {
            team: team.id,
            ..Default::default()
        };
        if let Some((_, _, Load::Done(tasks))) = &self.tasks {
            for t in tasks {
                k.ids.insert(t.id.to_ascii_lowercase());
                if let Some((prefix, _)) = t.custom_id.as_deref().and_then(|c| c.rsplit_once('-')) {
                    if !prefix.is_empty() && !k.prefixes.iter().any(|p| p == prefix) {
                        k.prefixes.push(prefix.to_string());
                    }
                }
            }
        }
        set_known(Some(k));
    }

    /// Results from the threads (call every frame). Returns toasts.
    pub fn poll(&mut self) -> Vec<(String, bool)> {
        let mut notes = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Connected(token, Ok((user, teams))) => {
                    let first = self.token.as_deref() != Some(token.as_str());
                    if first {
                        if let Err(e) = save_token(&token) {
                            notes.push((
                                format!("Connected to ClickUp, but the keychain said: {e}"),
                                false,
                            ));
                        }
                        self.token = Some(token);
                        self.token_input.clear();
                        self.tasks = None;
                        notes.push((format!("Connected to ClickUp as {}", user.name), true));
                    }
                    self.note = Some((format!("Connected as {}", user.name), true));
                    self.cfg.account = Some(user.name.clone());
                    if teams.is_empty() {
                        self.note = Some(("This ClickUp account has no workspace".into(), false));
                    }
                    self.me = Load::Done(user);
                    self.teams = Load::Done(teams);
                    self.refresh_known();
                }
                Msg::Connected(_, Err(e)) => {
                    self.note = Some((e.clone(), false));
                    self.me = Load::Failed(e);
                }
                Msg::Tasks(q, r) => {
                    // an answer for an older query is dropped
                    if self.tasks.as_ref().is_some_and(|(cur, _, _)| *cur == q) {
                        self.tasks = Some((q, Instant::now(), load(r)));
                        self.refresh_known();
                    }
                }
                Msg::Count(repo, r) => {
                    let n = r.ok().map(|all| self.open_in(&repo, &all));
                    let keep = self.counts.get(&repo).and_then(|c| c.1);
                    self.counts.insert(repo, (Instant::now(), n.or(keep)));
                }
                Msg::Detail(id, r) => {
                    self.details.insert(id, load(r.map(|d| *d)));
                }
                Msg::Statuses(list, r) => {
                    self.statuses.insert(list, load(r));
                }
                Msg::Spaces(team, r) => {
                    self.spaces.insert(team, load(r));
                }
                Msg::Lists(space, r) => {
                    self.lists.insert(space, load(r));
                }
                Msg::Prepared(details, statuses) => {
                    let mut failed = Vec::new();
                    for (id, r) in details {
                        if let Err(e) = &r {
                            failed.push(e.clone());
                        }
                        self.details.insert(id, load(r.map(|d| *d)));
                    }
                    for (list, r) in statuses {
                        self.statuses.insert(list, load(r));
                    }
                    match failed.first() {
                        Some(e) => {
                            self.preparing = None;
                            notes.push((
                                format!("Couldn't read the tasks from ClickUp: {e}"),
                                false,
                            ));
                        }
                        None => notes.extend(self.finish_start()),
                    }
                }
                Msg::Branches(repo, r) => {
                    let keep = matches!(self.branches.get(&repo), Some((_, Load::Done(_))));
                    match r {
                        Ok(b) => {
                            self.branches.insert(repo, (Instant::now(), Load::Done(b)));
                        }
                        // a failed re-read keeps the branches shown
                        Err(_) if keep => {}
                        Err(e) => {
                            self.branches
                                .insert(repo, (Instant::now(), Load::Failed(e)));
                        }
                    }
                }
                Msg::Wrote(chat, lines) => {
                    for (text, ok) in lines {
                        self.chat_notes.push((chat, text.clone()));
                        if !ok {
                            notes.push((text, false));
                        }
                    }
                }
                Msg::Watched(r, started) => {
                    self.watch_busy = false;
                    // a failed read is tried again at the next round (offline, rate limit …)
                    if let Ok(tasks) = r {
                        let me = self.me.done().map(|u| u.id);
                        let raised = self.cfg.watch.take(&tasks, me, started);
                        self.new_work |= !raised.is_empty();
                        // one line per project: "ClickUp · askmepagev2 — 2 new tasks in …"
                        for (repo, alerts) in self.by_project(raised) {
                            let line = watch::summary(&alerts);
                            let (title, line) = match repo {
                                Some(r) => {
                                    let name = folder_name(&r);
                                    let line = line.replacen(
                                        "ClickUp — ",
                                        &format!("ClickUp · {name} — "),
                                        1,
                                    );
                                    (format!("ClickUp · {name}"), line)
                                }
                                None => ("ClickUp".to_string(), line),
                            };
                            if self.cfg.watch.system {
                                crate::notifications::send(&title, &line, None);
                            }
                            notes.push((line, true));
                        }
                    }
                }
            }
        }
        self.watch_tick();
        notes
    }

    // ------------------------------------------------------------------ watched Lists

    /// Read the watched Lists when it's time (every `watch::EVERY_SECS`, only what changed since
    /// the last read; everything when a List was just added), and wake up for the next round.
    fn watch_tick(&mut self) {
        if self.demo || self.cfg.watch.lists.is_empty() || self.watch_busy {
            return;
        }
        let (Some(token), Some(team)) = (self.token.clone(), self.team()) else {
            return;
        };
        let every = Duration::from_secs(watch::EVERY_SECS);
        if let Some(at) = self.watch_at {
            let left = every.saturating_sub(at.elapsed());
            if !left.is_zero() {
                if let Some(c) = &self.ctx {
                    c.request_repaint_after(left);
                }
                return;
            }
        }
        self.watch_at = Some(Instant::now());
        self.watch_busy = true;
        let w = &self.cfg.watch;
        let lists: Vec<String> = w.lists.iter().map(|l| l.id.clone()).collect();
        let mine = if w.mine_only {
            self.me.done().map(|u| u.id)
        } else {
            None
        };
        // a minute of overlap: nothing slips between two reads
        let since = (!w.needs_baseline() && w.since > 0).then(|| w.since - 60_000);
        let started = now_ms();
        self.spawn(move || {
            let mut all = Vec::new();
            for page in 0..MAX_PAGES {
                match get(
                    &token,
                    &watch::query_path(&team.id, &lists, mine, since, page),
                ) {
                    Ok(v) => {
                        let (tasks, last) = parse_tasks(&v);
                        all.extend(tasks);
                        if last {
                            break;
                        }
                    }
                    Err(e) => return Msg::Watched(Err(e), started),
                }
            }
            Msg::Watched(Ok(all), started)
        });
    }

    /// Watch / stop watching a List (its tasks are learnt at the next read — no alerts for them).
    pub fn set_watch(&mut self, list: &str, name: &str, space: &str, on: bool) {
        self.cfg.watch.set(list, name, space, on, now_ms());
        // read soon: the new List's tasks are learnt right away
        self.watch_at = None;
    }

    /// Alerts grouped by the project their List is linked to (in the order first met; the
    /// unlinked ones last).
    fn by_project(&self, alerts: Vec<watch::Alert>) -> Vec<(Option<PathBuf>, Vec<watch::Alert>)> {
        let mut out: Vec<(Option<PathBuf>, Vec<watch::Alert>)> = Vec::new();
        for a in alerts {
            let repo = self.cfg.repo_for(&a.list_id, &a.space).cloned();
            match out.iter_mut().find(|(r, _)| *r == repo) {
                Some((_, v)) => v.push(a),
                None => out.push((repo, vec![a])),
            }
        }
        out.sort_by_key(|(r, _)| r.is_none());
        out
    }

    /// The project a watched List belongs to (its own link, else its space's).
    pub fn watch_project(&self, list: &watch::WatchList) -> Option<&PathBuf> {
        self.cfg.repo_for(&list.id, &list.space)
    }

    /// The unseen alert of a task.
    pub fn alert_of(&self, task: &str) -> Option<&watch::Alert> {
        self.cfg.watch.alert_of(task)
    }

    /// Open tasks of `all` that belong to `repo`'s Lists (or to no project yet).
    fn open_in(&self, repo: &std::path::Path, all: &[Task]) -> usize {
        all.iter()
            .filter(|t| t.parent.is_none() && !t.status.finished())
            .filter(|t| self.cfg.scope(&t.list.id, &t.space, repo) == Scope::Here)
            .count()
    }

    /// Open tasks of a project's Lists for the sidebar's Tasks row — with the project's own
    /// filter (yours only when its page says so); read on a thread, again every 5 minutes while
    /// asked. None = not connected, no List linked to the project, or still reading.
    pub fn project_count(&mut self, repo: &std::path::Path) -> Option<usize> {
        if !self.connected() {
            return None;
        }
        let key = repo.to_path_buf();
        let fresh = self
            .counts
            .get(&key)
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(300));
        if !fresh && !self.demo {
            let f = self
                .cfg
                .filter_for(&Self::page_key(Some(repo)))
                .cloned()
                .unwrap_or_else(|| self.cfg.default_filter(repo));
            // nothing linked: no count (a whole workspace read is too much for a number)
            if f.space.is_none() && f.list.is_none() {
                return None;
            }
            if let (Some(team), Some(token)) = (self.team(), self.token.clone()) {
                let me = self.me.done().map(|u| u.id);
                let q = Query {
                    team: team.id,
                    assignee: if f.mine { me } else { None },
                    space: f.space.clone(),
                    list: f.list.clone(),
                    lists: Vec::new(),
                    include_closed: false,
                };
                let keep = self.counts.get(&key).and_then(|c| c.1);
                self.counts.insert(key.clone(), (Instant::now(), keep));
                let repo2 = key.clone();
                self.spawn(move || Msg::Count(repo2, load_tasks(&token, &q)));
            }
        }
        if self.demo {
            if let Some((_, _, Load::Done(all))) = &self.tasks {
                return Some(self.open_in(repo, all));
            }
        }
        self.counts.get(&key).and_then(|c| c.1)
    }

    /// The task was opened / ticked: its alert is seen.
    pub fn seen(&mut self, task: &str) {
        self.cfg.watch.seen(task);
    }

    /// Unseen alerts — of every List (`repo` None), or of the Lists linked to a project.
    pub fn alert_count(&self, repo: Option<&std::path::Path>) -> usize {
        self.cfg
            .watch
            .alerts
            .iter()
            .filter(|a| match repo {
                None => true,
                Some(r) => self
                    .cfg
                    .repo_for(&a.list_id, &a.space)
                    .is_some_and(|x| crate::shell::model::same(x, r)),
            })
            .count()
    }

    /// What the page asked for since the last call (✨ Ask an agent, Start).
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Lines to show in agent chats: (chat id, text).
    pub fn take_chat_notes(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.chat_notes)
    }

    // ------------------------------------------------------------------ starting chats

    // ------------------------------------------------------------------ tasks in chats

    /// Every frame: the chat "Add to …" in the start bar sends ticked tasks to.
    pub fn set_chat_target(&mut self, target: Option<(u64, String, PathBuf)>) {
        self.chat_target = target;
    }

    /// "Add to …" in the start bar: the ticked tasks go to the target chat.
    fn add_ticked(&mut self, chat: u64, tasks: Vec<(Task, PathBuf)>) {
        self.begin(Preparing {
            one_by_one: true,
            kind: AgentKind::Claude,
            model: String::new(),
            tasks,
            add_to: Some(chat),
        });
    }

    /// Every frame: the tasks agent chats are working on. Tasks ticked before they went to a
    /// chat (from another page) are unticked. Demos keep their made-up ones.
    pub fn set_in_chat(&mut self, map: HashMap<String, InChat>) {
        if self.demo {
            return;
        }
        self.in_chat = map;
        if !self.in_chat.is_empty() {
            let busy = &self.in_chat;
            self.ticked.retain(|id| !busy.contains_key(id));
        }
    }

    /// The chat working on task `id`, if any.
    pub fn in_chat_of(&self, id: &str) -> Option<&InChat> {
        self.in_chat.get(id)
    }

    // ------------------------------------------------------------------ the start bar's choices

    /// The agent + model the start bar shows: the first project's, else this session's.
    fn bar_agent(&self, keys: &[PathBuf]) -> (Option<AgentKind>, Option<String>) {
        match keys.first() {
            Some(r) => {
                let p = self.cfg.prefs(r);
                (p.agent, p.model)
            }
            None => (self.bar.kind, self.bar.model.clone()),
        }
    }

    /// Remember the agent + model for these projects (or for this session when there are none).
    fn set_bar_agent(&mut self, keys: &[PathBuf], kind: AgentKind, model: String) {
        if keys.is_empty() {
            self.bar.kind = Some(kind);
            self.bar.model = Some(model);
            return;
        }
        for r in keys {
            let mut p = self.cfg.prefs(r);
            p.agent = Some(kind);
            p.model = Some(model.clone());
            self.cfg.set_prefs(p);
        }
    }

    /// Move to / Tick / Comment as the start bar shows them: the first project's, else the
    /// defaults.
    fn bar_write(&self, keys: &[PathBuf]) -> work::WriteOpts {
        match keys.first() {
            Some(r) => self.cfg.write_opts(r),
            None => work::WriteOpts {
                move_status: self.cfg.move_status,
                tick: self.cfg.tick,
                comment: self.cfg.comment,
                pr: false,
            },
        }
    }

    /// Change one of them for these projects (the defaults when there are none).
    fn set_write(&mut self, keys: &[PathBuf], which: Write, on: bool) {
        if keys.is_empty() {
            *match which {
                Write::Move => &mut self.cfg.move_status,
                Write::Tick => &mut self.cfg.tick,
                Write::Comment => &mut self.cfg.comment,
            } = on;
            return;
        }
        for r in keys {
            let mut p = self.cfg.prefs(r);
            *match which {
                Write::Move => &mut p.move_status,
                Write::Tick => &mut p.tick,
                Write::Comment => &mut p.comment,
            } = Some(on);
            self.cfg.set_prefs(p);
        }
    }

    /// "Do them one by one" / "Start them side by side": read the ticked tasks in full (and their
    /// lists' statuses), then start (`finish_start`).
    fn start(
        &mut self,
        one_by_one: bool,
        kind: AgentKind,
        model: String,
        tasks: Vec<(Task, PathBuf)>,
    ) {
        self.begin(Preparing {
            one_by_one,
            kind,
            model,
            tasks,
            add_to: None,
        });
    }

    /// Hand tasks to an agent chat that's already there (`#` in its message box, Add to … in
    /// the start bar): they're read in full like a start, then `Event::AddToChat`.
    pub fn add_to_chat(&mut self, chat: u64, repo: &std::path::Path, ids: &[String]) -> bool {
        let Some((_, _, Load::Done(all))) = &self.tasks else {
            return false;
        };
        let tasks: Vec<(Task, PathBuf)> = ids
            .iter()
            .filter_map(|id| all.iter().find(|t| &t.id == id))
            .map(|t| (t.clone(), repo.to_path_buf()))
            .collect();
        if tasks.is_empty() || self.preparing.is_some() {
            return false;
        }
        self.begin(Preparing {
            one_by_one: true,
            kind: AgentKind::Claude,
            model: String::new(),
            tasks,
            add_to: Some(chat),
        });
        true
    }

    /// Tasks `#` in a chat's message box offers: the loaded ones of `repo`'s Lists (all of
    /// them when none is linked to it), not already in a chat — (id, key, name, status).
    pub fn picks(&self, repo: &std::path::Path) -> Vec<(String, String, String, String)> {
        let Some((_, _, Load::Done(all))) = &self.tasks else {
            return Vec::new();
        };
        let linked = |t: &Task| self.cfg.repo_for(&t.list.id, &t.space);
        let any_mapped = all.iter().any(|t| linked(t).is_some_and(|r| r == repo));
        all.iter()
            .filter(|t| !self.in_chat.contains_key(&t.id))
            .filter(|t| !any_mapped || linked(t).is_some_and(|r| r == repo))
            .filter(|t| !t.status.finished())
            .take(60)
            .map(|t| (t.id.clone(), t.key(), t.name.clone(), t.status.name.clone()))
            .collect()
    }

    /// Read what a start (or an add) needs, then `finish_start`.
    fn begin(&mut self, prep: Preparing) {
        if prep.tasks.is_empty() || self.preparing.is_some() {
            return;
        }
        let tasks = prep.tasks.clone();
        self.preparing = Some(prep);
        let need: Vec<String> = tasks
            .iter()
            .map(|(t, _)| t.id.clone())
            .filter(|id| self.details.get(id).and_then(Load::done).is_none())
            .collect();
        let mut lists: Vec<String> = Vec::new();
        for (t, repo) in &tasks {
            if self.cfg.write_opts(repo).move_status {
                let have = self.statuses.get(&t.list.id).and_then(Load::done).is_some();
                if !have && !t.list.id.is_empty() && !lists.contains(&t.list.id) {
                    lists.push(t.list.id.clone());
                }
            }
        }
        if (need.is_empty() && lists.is_empty()) || self.demo {
            let notes = self.finish_start();
            self.note = notes.into_iter().next();
            return;
        }
        let Some(token) = self.token.clone() else {
            self.preparing = None;
            return;
        };
        self.spawn(move || {
            let details = need
                .into_iter()
                .map(|id| {
                    let r = load_detail(&token, &id).map(Box::new);
                    (id, r)
                })
                .collect();
            let statuses = lists
                .into_iter()
                .map(|l| {
                    let r = load_statuses(&token, &l);
                    (l, r)
                })
                .collect();
            Msg::Prepared(details, statuses)
        });
    }

    /// A project's start-from branch and pull request as the start bar shows them: the
    /// remembered choices while those branches still exist, else the defaults (develop …).
    fn branch_choices(&self, repo: &std::path::Path) -> Finish {
        let prefs = self.cfg.prefs(repo);
        let (start, base, into) = self.shown_branches(repo);
        // a pull request from the branch it works on into that same branch makes no sense
        let same = prefs.direct && self.local_name(repo, &start) == base;
        let pr = (prefs.pr && !same).then_some(work::PrChoice {
            base,
            draft: prefs.draft,
        });
        let merge = (prefs.merge && !prefs.pr).then_some(work::MergeChoice {
            into,
            push: prefs.merge_push,
        });
        Finish {
            start,
            direct: prefs.direct,
            pr,
            merge,
        }
    }

    /// A branch as the local one: `origin/x` → `x` when there's no local `origin/x`.
    fn local_name(&self, repo: &std::path::Path, branch: &str) -> String {
        match self.branches.get(repo).and_then(|(_, l)| l.done()) {
            Some(b)
                if !b.local.iter().any(|l| l == branch) && b.remote.iter().any(|r| r == branch) =>
            {
                branch
                    .split_once('/')
                    .map_or(branch, |(_, rest)| rest)
                    .to_string()
            }
            _ => branch.to_string(),
        }
    }

    /// (start from, pull request into) for a project — "" while its branches aren't read and
    /// nothing is remembered.
    fn shown_branches(&self, repo: &std::path::Path) -> (String, String, String) {
        let prefs = self.cfg.prefs(repo);
        let b = self.branches.get(repo).and_then(|(_, l)| l.done());
        let start = work::chosen(
            &prefs.start,
            b.map(|b| b.start_choices()).as_deref(),
            b.and_then(|b| b.start_default()),
        );
        let base = work::chosen(
            &prefs.pr_base,
            b.map(|b| b.pr_choices()).as_deref(),
            b.and_then(|b| b.pr_default()),
        );
        let into = work::chosen(
            &prefs.merge_into,
            b.map(|b| b.pr_choices()).as_deref(),
            b.and_then(|b| b.pr_default()),
        );
        (start, base, into)
    }

    /// Everything is read: build the prompts / links and hand them to the app.
    fn finish_start(&mut self) -> Vec<(String, bool)> {
        let Some(pr) = self.preparing.take() else {
            return Vec::new();
        };
        // one start per repository, in the order of the first task of each
        let mut by_repo: Vec<(PathBuf, Vec<Prepared>)> = Vec::new();
        for (t, repo) in &pr.tasks {
            let Some(d) = self.details.get(&t.id).and_then(Load::done) else {
                continue;
            };
            let opts = self.cfg.write_opts(repo);
            let statuses = self
                .statuses
                .get(&t.list.id)
                .and_then(Load::done)
                .cloned()
                .unwrap_or_default();
            let target =
                work::status_target(&d.task.status, &statuses, self.cfg.status_for(&t.list.id));
            let start_to = target.as_deref().filter(|_| opts.move_status);
            let done = work::done_target(
                &d.task.status,
                start_to,
                &statuses,
                self.cfg.done_status_for(&t.list.id),
            );
            let p = work::prepare(d, target.as_deref(), done.as_deref(), opts);
            match by_repo.iter_mut().find(|(r, _)| r == repo) {
                Some((_, v)) => v.push(p),
                None => by_repo.push((repo.clone(), vec![p])),
            }
        }
        let n: usize = by_repo.iter().map(|(_, v)| v.len()).sum();
        if let Some(chat) = pr.add_to {
            let tasks: Vec<Prepared> = by_repo.into_iter().flat_map(|(_, v)| v).collect();
            if self.demo {
                return vec![(format!("(demo) would add {n} task(s) to the chat"), true)];
            }
            if !tasks.is_empty() {
                self.events.push(Event::AddToChat { chat, tasks });
            }
            self.ticked.clear();
            return Vec::new();
        }
        if self.demo {
            return vec![(
                format!("(demo) would start {n} task(s) — demos never run an agent"),
                true,
            )];
        }
        for (repo, tasks) in by_repo {
            let f = self.branch_choices(&repo);
            self.events.push(Event::Start {
                repo,
                base: f.start,
                kind: pr.kind,
                model: pr.model.clone(),
                one_by_one: pr.one_by_one,
                tasks,
                pr: f.pr,
                direct: f.direct,
                merge: f.merge,
            });
        }
        self.ticked.clear();
        if let Some(c) = &self.ctx {
            c.request_repaint();
        }
        Vec::new()
    }

    // ------------------------------------------------------------------ write-back

    /// What an agent chat reported: send the write-back it allows, on a thread.
    pub fn on_chat_event(&mut self, e: ChatEvent) {
        let token = self.token.clone();
        let demo = self.demo;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let (chat, calls, mut lines) = match &e {
                ChatEvent::Started { chat, link } => (
                    *chat,
                    work::plan_started(link).into_iter().collect::<Vec<_>>(),
                    Vec::new(),
                ),
                ChatEvent::PrOpened {
                    chat,
                    link,
                    url,
                    after,
                } => (*chat, work::plan_pr(link, url, *after), Vec::new()),
                ChatEvent::Finished {
                    chat,
                    link,
                    text,
                    after,
                    worktree,
                    base,
                    branch,
                    agent,
                } => {
                    let files = changed_files(worktree, base);
                    let plan = work::plan_finished(link, text, *after, files, branch, agent);
                    (*chat, plan.calls, plan.notes)
                }
            };
            lines.extend(work::execute(calls, |c| match (&token, demo) {
                (_, true) => Err("demo — nothing is sent".to_string()),
                (Some(t), false) => request(t, c).map(|_| ()),
                (None, false) => Err("ClickUp isn't connected any more".to_string()),
            }));
            if !lines.is_empty() {
                let _ = tx.send(Msg::Wrote(chat, lines));
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }
        });
    }

    /// Dev only (`FOXGIT_DEMO=clickup[:detail|start|settings]`): made-up tasks, no network.
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, arg: &str, repos: &[(PathBuf, String)]) {
        page::demo(self, arg, repos);
    }

    /// Dev only (`FOXGIT_DEMO=…,cuwatch`): the made-up tasks' Lists are watched and three of
    /// them are new / reopened / assigned to you — the orange dots and chips, no network.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn demo_watch(&mut self) {
        let Some((_, _, Load::Done(tasks))) = &self.tasks else {
            return;
        };
        let mut w = watch::Watch::default();
        for t in tasks {
            if !w.watches(&t.list.id) {
                w.set(&t.list.id, &t.list.name, &t.space, true, 0);
            }
        }
        let kinds = [
            watch::AlertKind::New,
            watch::AlertKind::Reopened,
            watch::AlertKind::Assigned,
        ];
        for (t, kind) in tasks.iter().skip(1).step_by(3).zip(kinds) {
            w.alerts.push(watch::Alert {
                task: t.id.clone(),
                key: t.key(),
                name: t.name.clone(),
                url: t.url.clone(),
                list_id: t.list.id.clone(),
                list: t.list.name.clone(),
                space: t.space.clone(),
                status: t.status.name.clone(),
                kind,
                at: 0,
            });
        }
        self.cfg.watch = w;
    }
}

/// Dev only: the Inbox page shows ClickUp.
#[cfg(debug_assertions)]
pub fn show_in_inbox(ctx: &egui::Context) {
    crate::linear::show_source(ctx, 2);
}

#[cfg(test)]
mod tests;

/// Now, in Unix milliseconds.
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A project's folder name ("askmepagev2").
pub(crate) fn folder_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string())
}
