//! The pure part of handing ClickUp tasks to agents: the prompt for a task, the
//! ```` ```clickup-done ```` block the agent ends with and matching it to checklist items, branch
//! names, which status means "in progress", and the write-back calls (status, ticks, comments)
//! — planned here, sent by `ClickUp::on_chat_event` through [`execute`] (so tests can run the
//! plan against a fake sender).

use super::{task_url, CheckItem, Detail, Status, Task};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Link: a ClickUp task an agent chat works on (saved with the chat)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LinkState {
    #[default]
    Waiting,
    Working,
    Done,
    Failed,
}

/// A ClickUp task linked to an agent chat, with the write-back allowed when it started.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Link {
    pub id: String,
    /// Shown: custom id or `#id`.
    pub key: String,
    pub name: String,
    pub url: String,
    /// Move the task to this status when its turn starts ("" = don't).
    pub status_to: String,
    /// Tick the checklist items the agent says it finished.
    pub tick: bool,
    /// Comment when done (and the PR link).
    pub comment: bool,
    /// The checklist when the chat started.
    pub items: Vec<CheckItem>,
    pub state: LinkState,
    pub commented: bool,
    pub pr_commented: bool,
    /// Items ticked already (ids).
    pub ticked: Vec<String>,
    /// Move the task to this status when it's done ("" = don't): after a good turn, or — with
    /// `pr` — once the pull request is open.
    pub done_to: String,
    /// A pull request is opened when the chat is done: the "done" status and the comment wait
    /// for it.
    pub pr: bool,
    /// Moved to `done_to` already.
    pub done_moved: bool,
}

/// One task ready to start: its first message, link and branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub prompt: String,
    pub link: Link,
    pub branch: String,
}

/// Write-back allowed in the start bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteOpts {
    pub move_status: bool,
    pub tick: bool,
    pub comment: bool,
    /// A pull request opens when the chat is done (the done status / comment wait for it).
    pub pr: bool,
}

/// "Open a pull request into [branch]" from the start bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrChoice {
    pub base: String,
    pub draft: bool,
}

/// "Merge into [branch]" from the start bar (`push`: and push it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeChoice {
    pub into: String,
    pub push: bool,
}

// ---------------------------------------------------------------------------
// Prompt
// ---------------------------------------------------------------------------

/// The line that ties a message to its task (each task's prompt has it once).
pub fn tag(id: &str) -> String {
    format!("ClickUp task id: {id}\n")
}

fn cut(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>().trim_end())
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The fenced block the agent is asked to end with (the done checklist items).
pub const DONE_FENCE: &str = "clickup-done";

/// The agent's message for one task.
pub fn task_prompt(d: &Detail) -> String {
    let t = &d.task;
    let mut p = format!("Work on ClickUp task {}: {}\n", t.key(), t.name.trim());
    p.push_str(&tag(&t.id));
    let url = if t.url.is_empty() {
        task_url(&t.id)
    } else {
        t.url.clone()
    };
    p.push_str(&format!("Link: {url}\n"));
    let mut facts = Vec::new();
    if !t.status.name.is_empty() {
        facts.push(format!("Status: {}", t.status.name));
    }
    if !t.priority_label.is_empty() {
        facts.push(format!("Priority: {}", t.priority_label));
    }
    if !t.list.name.is_empty() {
        facts.push(format!("List: {}", t.list.name));
    }
    if !facts.is_empty() {
        p.push_str(&facts.join(" · "));
        p.push('\n');
    }
    if !d.markdown.trim().is_empty() {
        p.push_str("\n## Description\n");
        p.push_str(&cut(&d.markdown, 8000));
        p.push('\n');
    }
    let items = d.items();
    if !items.is_empty() {
        p.push_str("\n## Checklist\n");
        for i in &items {
            p.push_str(&format!(
                "{}- [{}] {}\n",
                "  ".repeat(i.depth as usize),
                if i.resolved { "x" } else { " " },
                one_line(&i.name)
            ));
        }
    }
    if !d.subtasks.is_empty() {
        p.push_str("\n## Subtasks\n");
        for s in d.subtasks.iter().take(30) {
            p.push_str(&format!("- {} ({})\n", one_line(&s.name), s.status.name));
        }
    }
    if !d.comments.is_empty() {
        p.push_str("\n## Recent comments (newest first)\n");
        for c in d.comments.iter().take(5) {
            p.push_str(&format!(
                "- {}: {}\n",
                c.author,
                cut(&one_line(&c.text), 400)
            ));
        }
    }
    p.push_str("\n## How to work\n");
    p.push_str("- Work in this repository and keep the change focused on this task.\n");
    p.push_str(&format!(
        "- Commit your work with a clear message that mentions {}.\n",
        t.commit_ref()
    ));
    if items.iter().any(|i| !i.resolved) {
        p.push_str(&format!(
            "- When you finish, list the checklist items you completed — each item's text copied exactly, one per line — in a fenced block like this (leave it empty if you completed none):\n```{DONE_FENCE}\nItem text\n```\n"
        ));
    }
    p
}

// ---------------------------------------------------------------------------
// ```clickup-done``` + checklist matching
// ---------------------------------------------------------------------------

fn is_fence(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("```") || t.starts_with("~~~")
}

/// An item line without its bullet / checkbox / number / quotes. `None` for an unticked box.
fn clean_item(line: &str) -> Option<String> {
    let mut t = line.trim();
    loop {
        let before = t;
        for b in ["- ", "* ", "+ ", "• ", "– ", "— "] {
            t = t.strip_prefix(b).unwrap_or(t).trim_start();
        }
        if before == t {
            break;
        }
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("[ ]") {
        return None;
    }
    if lower.starts_with("[x]") {
        t = t[3..].trim_start();
    }
    for mark in ["✔", "✅", "☑", "✓"] {
        t = t.strip_prefix(mark).unwrap_or(t).trim_start();
    }
    // "1. " / "1) "
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            t = r.trim_start();
        }
    }
    let t = t.trim();
    for (a, b) in [
        ("`", "`"),
        ("\"", "\""),
        ("“", "”"),
        ("'", "'"),
        ("**", "**"),
    ] {
        if t.len() > a.len() + b.len() && t.starts_with(a) && t.ends_with(b) {
            return Some(t[a.len()..t.len() - b.len()].trim().to_string());
        }
    }
    Some(t.to_string())
}

/// The items in the agent's last ```` ```clickup-done ```` block (`None`: there's no block).
pub fn parse_done(text: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().rposition(|l| {
        is_fence(l)
            && l.trim()
                .trim_start_matches(['`', '~'])
                .trim()
                .eq_ignore_ascii_case(DONE_FENCE)
    })?;
    let mut out = Vec::new();
    for l in &lines[start + 1..] {
        if is_fence(l) {
            break;
        }
        let Some(item) = clean_item(l) else {
            continue;
        };
        let none = ["none", "(none)", "n/a", "nothing", "-", "item text"];
        if item.is_empty() || none.contains(&item.to_lowercase().as_str()) {
            continue;
        }
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Some(out)
}

/// For loose matching: lower case, punctuation and quotes as spaces, single spaces.
pub fn normalize(s: &str) -> String {
    let mapped: String = s
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_punctuation() || "“”‘’–—…•·".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Default, PartialEq)]
pub struct Matched {
    /// Indices of `items` to tick.
    pub tick: Vec<usize>,
    /// Matched, but ticked already.
    pub already: Vec<usize>,
    /// Lines that match no item.
    pub unmatched: Vec<String>,
    /// Lines that match several items (never ticked).
    pub ambiguous: Vec<String>,
}

/// Match the agent's lines to checklist items: the exact text first, then loosely
/// ([`normalize`]); a line that fits more than one item ticks nothing.
pub fn match_items(done: &[String], items: &[CheckItem]) -> Matched {
    let mut m = Matched::default();
    for d in done {
        let exact: Vec<usize> = (0..items.len())
            .filter(|&i| items[i].name.trim() == d.trim())
            .collect();
        let hits = if exact.is_empty() {
            let n = normalize(d);
            if n.is_empty() {
                Vec::new()
            } else {
                (0..items.len())
                    .filter(|&i| normalize(&items[i].name) == n)
                    .collect()
            }
        } else {
            exact
        };
        match hits.as_slice() {
            [] => m.unmatched.push(d.clone()),
            [i] if items[*i].resolved => {
                if !m.already.contains(i) {
                    m.already.push(*i);
                }
            }
            [i] => {
                if !m.tick.contains(i) {
                    m.tick.push(*i);
                }
            }
            _ => m.ambiguous.push(d.clone()),
        }
    }
    m
}

// ---------------------------------------------------------------------------
// Branch names
// ---------------------------------------------------------------------------

/// Up to five ASCII words of a task name, lower case, dash-joined (≤ 40 characters).
pub fn name_slug(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5)
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let mut s = words.join("-");
    s.truncate(40);
    s.trim_matches('-').to_string()
}

fn clean_ref(raw: &str) -> String {
    raw.trim_start_matches('#')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn branch(reference: &str, name: &str) -> String {
    let slug = name_slug(name);
    if slug.is_empty() {
        format!("cu/{}", clean_ref(reference))
    } else {
        format!("cu/{}-{slug}", clean_ref(reference))
    }
}

/// `cu/<custom id or id>-<slug>`.
pub fn branch_for(t: &Task) -> String {
    let reference = t
        .custom_id
        .clone()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| t.id.clone());
    branch(&reference, &t.name)
}

/// The branch of a chat doing these tasks: one = [`branch_for`]; several (one by one) =
/// `cu/<ref1>-<ref2>-<ref3>[-and-<n>-more]`.
pub fn batch_branch(links: &[&Link]) -> String {
    match links {
        [] => "cu/tasks".into(),
        [one] => branch(&one.key, &one.name),
        _ => {
            let refs: Vec<String> = links.iter().take(3).map(|l| clean_ref(&l.key)).collect();
            let mut b = format!("cu/{}", refs.join("-"));
            if links.len() > 3 {
                b.push_str(&format!("-and-{}-more", links.len() - 3));
            }
            b
        }
    }
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

/// The status that means "being worked on" in a list: an in-progress-like custom one, else the
/// first custom one (none: the list has only open / closed).
pub fn choose_progress(statuses: &[Status]) -> Option<&Status> {
    let custom: Vec<&Status> = statuses.iter().filter(|s| s.kind == "custom").collect();
    let words = ["progress", "doing", "working", "started", "develop", "wip"];
    custom
        .iter()
        .find(|s| {
            let n = normalize(&s.name);
            words.iter().any(|w| n.contains(w))
        })
        .or_else(|| custom.first())
        .copied()
}

/// Where to move a task when its agent starts: the status picked for its list (`saved`; "" =
/// don't move), else [`choose_progress`] — and nothing when the task is there or further along
/// already, or done.
pub fn status_target(current: &Status, statuses: &[Status], saved: Option<&str>) -> Option<String> {
    if current.finished() || saved == Some("") {
        return None;
    }
    let target: Status = match saved {
        Some(s) => match statuses.iter().find(|x| x.name.eq_ignore_ascii_case(s)) {
            Some(x) => x.clone(),
            // statuses not read: trust the saved name
            None if statuses.is_empty() => Status {
                name: s.to_string(),
                ..Default::default()
            },
            None => choose_progress(statuses)?.clone(),
        },
        None => choose_progress(statuses)?.clone(),
    };
    if target.name.eq_ignore_ascii_case(&current.name) {
        return None;
    }
    if !statuses.is_empty() {
        let cur = statuses
            .iter()
            .find(|x| x.name.eq_ignore_ascii_case(&current.name))
            .map(|x| x.order)
            .unwrap_or(current.order);
        if cur >= target.order {
            return None;
        }
    }
    Some(target.name)
}

/// The status that means "done, over to someone else" in a list: the first whose name has
/// "ready", "test" or "review" (none: don't move).
pub fn choose_done(statuses: &[Status]) -> Option<&Status> {
    let words = ["ready", "test", "review"];
    statuses.iter().find(|s| {
        let n = normalize(&s.name);
        words.iter().any(|w| n.contains(w))
    })
}

/// Where to move a task when it's done: the status picked for its list (`saved`; "" = don't
/// move), else [`choose_done`] — never backwards: it must come after the task's status and after
/// the status it's moved to when it starts (`start_to`). A finished task stays.
pub fn done_target(
    current: &Status,
    start_to: Option<&str>,
    statuses: &[Status],
    saved: Option<&str>,
) -> Option<String> {
    if current.finished() || saved == Some("") {
        return None;
    }
    let target: Status = match saved {
        Some(s) => match statuses.iter().find(|x| x.name.eq_ignore_ascii_case(s)) {
            Some(x) => x.clone(),
            // statuses not read: trust the saved name
            None if statuses.is_empty() => {
                return (!s.eq_ignore_ascii_case(&current.name)).then(|| s.to_string())
            }
            None => return None,
        },
        None => choose_done(statuses)?.clone(),
    };
    let order = |name: &str| {
        statuses
            .iter()
            .find(|x| x.name.eq_ignore_ascii_case(name))
            .map(|x| x.order)
    };
    let mut floor = order(&current.name).unwrap_or(current.order);
    if let Some(o) = start_to.and_then(order) {
        floor = floor.max(o);
    }
    (target.order > floor).then_some(target.name)
}

/// What to write back for a task at a point of its chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct AfterDone {
    /// Post the "done" comment (or, when a PR opened, its link).
    pub comment: bool,
    /// Move the task to its done status.
    pub move_done: bool,
}

/// A turn for the task ended well (tests passed too, with Auto-test): without a pull request
/// the task moves to its done status and gets the comment now; with one, both wait for it.
pub fn on_finished(l: &Link) -> AfterDone {
    AfterDone {
        comment: l.comment && !l.commented && !l.pr,
        move_done: !l.pr && !l.done_to.trim().is_empty() && !l.done_moved,
    }
}

/// A pull request was opened for the chat's branch: its link as a comment, and — when the
/// start asked for the PR — the done status, but only for a task whose turn went well.
pub fn on_pr(l: &Link) -> AfterDone {
    AfterDone {
        comment: l.comment && !l.pr_commented,
        move_done: l.pr
            && l.state == LinkState::Done
            && !l.done_to.trim().is_empty()
            && !l.done_moved,
    }
}

// ---------------------------------------------------------------------------
// Branches (start from / pull request into)
// ---------------------------------------------------------------------------

/// A repository's branches, for the start bar's pickers (read with libgit2 on a thread).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Branches {
    pub local: Vec<String>,
    /// Remote-tracking ones: "origin/develop".
    pub remote: Vec<String>,
    /// Checked out (None: detached).
    pub current: Option<String>,
    /// The remote's default branch ("main", from `origin/HEAD`).
    pub default: Option<String>,
}

impl Branches {
    fn remote_of(&self, name: &str) -> Option<&String> {
        self.remote
            .iter()
            .find(|r| r.split_once('/').is_some_and(|(_, b)| b == name))
    }

    fn has(&self, name: &str) -> bool {
        self.local.iter().any(|b| b == name) || self.remote_of(name).is_some()
    }

    /// What a chat starts from: `develop` (local, else `origin/develop`), else the default
    /// branch, else the current one.
    pub fn start_default(&self) -> Option<String> {
        let pick = |name: &str| {
            if self.local.iter().any(|b| b == name) {
                Some(name.to_string())
            } else {
                self.remote_of(name).cloned()
            }
        };
        pick("develop")
            .or_else(|| self.default.as_deref().and_then(pick))
            .or_else(|| self.current.clone())
    }

    /// What a pull request goes into: `develop` if there is one, else the default branch, else
    /// the current one (names as on the remote: no "origin/").
    pub fn pr_default(&self) -> Option<String> {
        if self.has("develop") {
            return Some("develop".into());
        }
        self.default
            .clone()
            .filter(|d| self.has(d))
            .or_else(|| self.current.clone())
    }

    /// Start-from choices: local branches, then remote ones without a local branch.
    pub fn start_choices(&self) -> Vec<String> {
        let mut v = self.local.clone();
        for r in &self.remote {
            let name = r.split_once('/').map_or(r.as_str(), |(_, b)| b);
            if !self.local.iter().any(|l| l == name) {
                v.push(r.clone());
            }
        }
        v
    }

    /// Pull-request base choices: branch names, local and remote, once each.
    pub fn pr_choices(&self) -> Vec<String> {
        let mut v = self.local.clone();
        for r in &self.remote {
            let name = r.split_once('/').map_or(r.as_str(), |(_, b)| b);
            if !v.iter().any(|x| x == name) {
                v.push(name.to_string());
            }
        }
        v
    }
}

/// A remembered branch while it's still there (or the branches aren't read yet), else the
/// default ("" when there's none).
pub fn chosen(saved: &str, choices: Option<&[String]>, default: Option<String>) -> String {
    let saved = saved.trim();
    if !saved.is_empty() && choices.is_none_or(|c| c.iter().any(|x| x == saved)) {
        return saved.to_string();
    }
    default.unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Prepared tasks
// ---------------------------------------------------------------------------

/// A task's first message, link and branch for a start (`done_to`: its status once done).
pub fn prepare(
    d: &Detail,
    status_to: Option<&str>,
    done_to: Option<&str>,
    o: WriteOpts,
) -> Prepared {
    let items = d.items();
    let t = &d.task;
    Prepared {
        prompt: task_prompt(d),
        branch: branch_for(t),
        link: Link {
            id: t.id.clone(),
            key: t.key(),
            name: t.name.clone(),
            url: if t.url.is_empty() {
                task_url(&t.id)
            } else {
                t.url.clone()
            },
            status_to: if o.move_status {
                status_to.unwrap_or_default().to_string()
            } else {
                String::new()
            },
            tick: o.tick && items.iter().any(|i| !i.resolved),
            comment: o.comment,
            items,
            done_to: done_to.unwrap_or_default().to_string(),
            pr: o.pr,
            ..Default::default()
        },
    }
}

/// The pull request of a chat doing these tasks: the task's name, or "ClickUp: 5 tasks (#z9 …)".
pub fn pr_title(links: &[Link]) -> String {
    match links {
        [] => "ClickUp tasks".into(),
        [one] => one.name.trim().to_string(),
        [a, b] => format!("ClickUp: 2 tasks ({}, {})", a.key, b.key),
        [first, ..] => format!("ClickUp: {} tasks ({} …)", links.len(), first.key),
    }
}

/// Its body: every task as `- [name](url) (key)`, then what the agent said (without its
/// ```` ```clickup-done ```` block).
pub fn pr_body(links: &[Link], summary: &str, agent: &str) -> String {
    let mut b = String::from(if links.len() == 1 {
        "ClickUp task:\n"
    } else {
        "ClickUp tasks:\n"
    });
    for l in links {
        b.push_str(&format!(
            "- [{}]({}) ({})\n",
            one_line(&l.name),
            l.url,
            l.key
        ));
    }
    let summary = strip_done_block(summary);
    if !summary.trim().is_empty() {
        b.push_str(&format!("\n## Summary\n{}\n", summary.trim()));
    }
    b.push_str(&format!("\n_Opened by FoxLayers when {agent} finished._"));
    b
}

/// `text` without its ```` ```clickup-done ```` blocks.
pub fn strip_done_block(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for l in text.lines() {
        let fence = is_fence(l);
        if !skipping
            && fence
            && l.trim()
                .trim_start_matches(['`', '~'])
                .trim()
                .eq_ignore_ascii_case(DONE_FENCE)
        {
            skipping = true;
            continue;
        }
        if skipping {
            if fence {
                skipping = false;
            }
            continue;
        }
        out.push(l);
    }
    out.join("\n").trim_end().to_string()
}

/// The title of a chat doing several tasks one by one.
pub fn batch_title(links: &[&Link]) -> String {
    match links {
        [] => "ClickUp tasks".into(),
        [one] => format!("{} {}", one.key, one.name),
        [first, rest @ ..] => format!("{} {} (+{} more)", first.key, first.name, rest.len()),
    }
}

// ---------------------------------------------------------------------------
// Write-back calls
// ---------------------------------------------------------------------------

/// One REST call.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub method: &'static str,
    /// After the API base, with its query.
    pub path: String,
    pub body: Option<Value>,
}

impl Call {
    pub fn get(path: &str) -> Self {
        Call {
            method: "GET",
            path: path.to_string(),
            body: None,
        }
    }

    pub fn put(path: String, body: Value) -> Self {
        Call {
            method: "PUT",
            path,
            body: Some(body),
        }
    }

    pub fn post(path: String, body: Value) -> Self {
        Call {
            method: "POST",
            path,
            body: Some(body),
        }
    }
}

/// A call and what to say about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub call: Call,
    pub done: String,
    pub failed: String,
    /// A checklist tick: (task key, item text) — ticks are reported together.
    pub tick: Option<(String, String)>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub calls: Vec<Planned>,
    /// Said in the chat without a call (nothing matched …).
    pub notes: Vec<(String, bool)>,
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("“{n}”"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Move the task to its "in progress" status.
pub fn plan_started(l: &Link) -> Option<Planned> {
    if l.status_to.trim().is_empty() {
        return None;
    }
    Some(Planned {
        call: Call::put(
            format!("/task/{}", super::enc(&l.id)),
            json!({ "status": l.status_to }),
        ),
        done: format!("ClickUp {}: moved to “{}”", l.key, l.status_to),
        failed: format!("ClickUp {}: couldn't move it to “{}”", l.key, l.status_to),
        tick: None,
    })
}

/// The short "done" comment: who, which branch, how much — never the agent's own words.
pub fn comment_text(agent: &str, branch: &str, files: Option<usize>, ticked: usize) -> String {
    let mut c = format!("{agent} finished work on this task in FoxLayers.\nBranch: {branch}");
    match files {
        Some(0) => c.push_str("\nNo file changes."),
        Some(n) => c.push_str(&format!("\nFiles changed: {n}")),
        None => {}
    }
    if ticked > 0 {
        c.push_str(&format!("\nChecklist items ticked: {ticked}"));
    }
    c
}

/// Move the task to its done status.
pub fn plan_done(l: &Link) -> Option<Planned> {
    if l.done_to.trim().is_empty() {
        return None;
    }
    Some(Planned {
        call: Call::put(
            format!("/task/{}", super::enc(&l.id)),
            json!({ "status": l.done_to }),
        ),
        done: format!("ClickUp {}: moved to “{}”", l.key, l.done_to),
        failed: format!("ClickUp {}: couldn't move it to “{}”", l.key, l.done_to),
        tick: None,
    })
}

/// After a good turn for the task: tick what the agent listed (if allowed), then — as
/// [`on_finished`] says — move it to its done status and comment (once).
pub fn plan_finished(
    l: &Link,
    text: &str,
    after: AfterDone,
    files: Option<usize>,
    branch: &str,
    agent: &str,
) -> Plan {
    let comment = after.comment;
    let mut plan = Plan::default();
    let mut ticks = 0;
    if l.tick {
        // items ticked earlier count as resolved
        let items: Vec<CheckItem> = l
            .items
            .iter()
            .map(|i| CheckItem {
                resolved: i.resolved || l.ticked.contains(&i.id),
                ..i.clone()
            })
            .collect();
        match parse_done(text) {
            None if items.iter().any(|i| !i.resolved) => plan.notes.push((
                format!(
                    "ClickUp {}: the agent didn't list finished checklist items (no ```{DONE_FENCE} block) — nothing ticked",
                    l.key
                ),
                true,
            )),
            None => {}
            Some(done) => {
                let m = match_items(&done, &items);
                for i in &m.tick {
                    let it = &items[*i];
                    plan.calls.push(Planned {
                        call: Call::put(
                            format!(
                                "/checklist/{}/checklist_item/{}",
                                super::enc(&it.checklist),
                                super::enc(&it.id)
                            ),
                            json!({ "resolved": true }),
                        ),
                        done: format!("ClickUp {}: ticked “{}”", l.key, it.name),
                        failed: format!("ClickUp {}: couldn't tick “{}”", l.key, it.name),
                        tick: Some((l.key.clone(), it.name.clone())),
                    });
                }
                ticks = m.tick.len();
                if !m.unmatched.is_empty() {
                    plan.notes.push((
                        format!(
                            "ClickUp {}: not ticked, no checklist item has this text: {}",
                            l.key,
                            quoted(&m.unmatched)
                        ),
                        true,
                    ));
                }
                if !m.ambiguous.is_empty() {
                    plan.notes.push((
                        format!(
                            "ClickUp {}: not ticked, more than one checklist item fits: {}",
                            l.key,
                            quoted(&m.ambiguous)
                        ),
                        true,
                    ));
                }
            }
        }
    }
    if after.move_done {
        plan.calls.extend(plan_done(l));
    }
    if comment {
        plan.calls.push(Planned {
            call: Call::post(
                format!("/task/{}/comment", super::enc(&l.id)),
                json!({
                    "comment_text": comment_text(agent, branch, files, ticks),
                    "notify_all": false,
                }),
            ),
            done: format!("ClickUp {}: commented that it's done", l.key),
            failed: format!("ClickUp {}: couldn't comment", l.key),
            tick: None,
        });
    }
    plan
}

/// A pull request was opened for the task's branch: as [`on_pr`] says, move the task to its
/// done status, then comment the link.
pub fn plan_pr(l: &Link, url: &str, after: AfterDone) -> Vec<Planned> {
    let mut out = Vec::new();
    if after.move_done {
        out.extend(plan_done(l));
    }
    if after.comment && !url.trim().is_empty() {
        out.push(Planned {
            call: Call::post(
                format!("/task/{}/comment", super::enc(&l.id)),
                json!({ "comment_text": format!("Pull request: {url}"), "notify_all": false }),
            ),
            done: format!("ClickUp {}: commented the pull request link", l.key),
            failed: format!("ClickUp {}: couldn't comment the pull request link", l.key),
            tick: None,
        });
    }
    out
}

/// Send planned calls in order with `send`; returns the lines for the chat (ticks of a task
/// in one line).
pub fn execute(
    calls: Vec<Planned>,
    mut send: impl FnMut(&Call) -> Result<(), String>,
) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut ticked: Vec<(String, Vec<String>)> = Vec::new();
    for p in calls {
        match (send(&p.call), p.tick) {
            (Ok(()), Some((key, name))) => match ticked.iter_mut().find(|(k, _)| *k == key) {
                Some((_, v)) => v.push(name),
                None => ticked.push((key, vec![name])),
            },
            (Ok(()), None) => out.push((p.done, true)),
            (Err(e), _) => out.push((format!("{} — {e}", p.failed), false)),
        }
    }
    for (i, (key, names)) in ticked.into_iter().enumerate() {
        out.insert(
            i,
            (format!("ClickUp {key}: ticked {}", quoted(&names)), true),
        );
    }
    out
}
