//! Watched Lists: FoxLayers checks the ClickUp Lists you watch every couple of minutes (only
//! the tasks updated since the last look) and tells you about new tasks, reopened ones and tasks
//! newly assigned to you — a notification, the bell, an orange dot on the menus and a chip on
//! the task's row until you've seen it.
//!
//! Everything here is pure (unit-tested): what to ask ClickUp ([`query_path`]), what changed
//! ([`diff`]) and how to say it ([`summary`]). The polling lives in `clickup.rs`
//! (`ClickUp::poll` → `Msg::Watched`), the state in `Config::watch` (saved).

use super::{enc, Task};
use serde::{Deserialize, Serialize};

/// How often the watched Lists are read (seconds).
pub const EVERY_SECS: u64 = 120;
/// What's remembered about watched tasks (the most recently updated ones are kept).
const MAX_KNOWN: usize = 4000;
/// Unseen alerts kept.
const MAX_ALERTS: usize = 200;

/// The watched Lists and what FoxLayers knows about them (`Config::watch`, saved).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Watch {
    pub lists: Vec<WatchList>,
    /// Only tasks assigned to you.
    pub mine_only: bool,
    /// Also a system notification (the bell and the dots always).
    pub system: bool,
    /// The last good read (Unix ms): the next one asks for tasks updated after it.
    pub since: i64,
    /// Every watched task as it was at the last read.
    pub known: Vec<Known>,
    /// Not seen yet.
    pub alerts: Vec<Alert>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            lists: Vec::new(),
            mine_only: false,
            system: true,
            since: 0,
            known: Vec::new(),
            alerts: Vec::new(),
        }
    }
}

/// A watched List.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchList {
    pub id: String,
    pub name: String,
    /// Its space (for the project it's linked to through its space; "" = not known).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub space: String,
    /// When it was added (Unix ms): tasks created before that aren't "new".
    pub since: i64,
    /// Its tasks were read once (the first read only learns them — no alerts).
    pub baseline: bool,
}

/// A watched task as last seen.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub id: String,
    pub status: String,
    /// ClickUp's status type: open / custom / done / closed.
    pub kind: String,
    /// Assigned to you.
    pub mine: bool,
    pub updated: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AlertKind {
    #[default]
    New,
    Reopened,
    Assigned,
}

impl AlertKind {
    /// The row's chip.
    pub fn label(self) -> &'static str {
        match self {
            AlertKind::New => "New",
            AlertKind::Reopened => "Reopened",
            AlertKind::Assigned => "Assigned to you",
        }
    }
}

/// Something that happened to a watched task, until you've seen it.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Alert {
    pub task: String,
    pub key: String,
    pub name: String,
    pub url: String,
    pub list_id: String,
    pub list: String,
    pub space: String,
    pub status: String,
    pub kind: AlertKind,
    /// When FoxLayers noticed (Unix ms).
    pub at: i64,
}

impl Watch {
    pub fn watches(&self, list: &str) -> bool {
        self.lists.iter().any(|l| l.id == list)
    }

    /// Watch / stop watching a List (`now` = Unix ms).
    pub fn set(&mut self, id: &str, name: &str, space: &str, on: bool, now: i64) {
        if on && !self.watches(id) {
            self.lists.push(WatchList {
                id: id.into(),
                name: name.into(),
                space: space.into(),
                since: now,
                baseline: false,
            });
        } else if on {
            // watched before its space was known
            for l in self
                .lists
                .iter_mut()
                .filter(|l| l.id == id && l.space.is_empty())
            {
                l.space = space.into();
            }
        } else {
            self.lists.retain(|l| l.id != id);
            self.alerts.retain(|a| a.list_id != id);
        }
    }

    /// Some List still needs its first read (then everything is read, not just what changed).
    pub fn needs_baseline(&self) -> bool {
        self.lists.iter().any(|l| !l.baseline)
    }

    /// Forget an alert (the task was opened / ticked).
    pub fn seen(&mut self, task: &str) {
        self.alerts.retain(|a| a.task != task);
    }

    pub fn alert_of(&self, task: &str) -> Option<&Alert> {
        self.alerts.iter().find(|a| a.task == task)
    }

    /// Take in one read: the alerts it raised (already added to `self.alerts`).
    pub fn take(&mut self, fresh: &[Task], me: Option<u64>, now: i64) -> Vec<Alert> {
        let raised = diff(&self.known, &self.lists, fresh, me);
        // remember what each task looks like now
        for t in fresh {
            let k = known_of(t, me);
            match self.known.iter_mut().find(|x| x.id == t.id) {
                Some(x) => *x = k,
                None => self.known.push(k),
            }
            // a task that's done / closed now needs nothing from you
            if finished(&t.status.kind) {
                self.alerts.retain(|a| a.task != t.id);
            }
        }
        if self.known.len() > MAX_KNOWN {
            self.known.sort_by_key(|k| std::cmp::Reverse(k.updated));
            self.known.truncate(MAX_KNOWN);
        }
        for a in &raised {
            self.alerts.retain(|x| x.task != a.task);
            self.alerts.push(a.clone());
        }
        if self.alerts.len() > MAX_ALERTS {
            let cut = self.alerts.len() - MAX_ALERTS;
            self.alerts.drain(..cut);
        }
        for l in &mut self.lists {
            l.baseline = true;
        }
        self.since = now;
        raised
    }
}

fn finished(kind: &str) -> bool {
    matches!(kind, "done" | "closed")
}

/// A status that means "back to work" by its name (Re-open, Reopened, Re open …).
fn reopen_name(status: &str) -> bool {
    let s: String = status
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    s.starts_with("reopen")
}

fn known_of(t: &Task, me: Option<u64>) -> Known {
    Known {
        id: t.id.clone(),
        status: t.status.name.clone(),
        kind: t.status.kind.clone(),
        mine: me.is_some_and(|m| t.assignees.iter().any(|a| a.id == m)),
        updated: t.updated.unwrap_or(0),
    }
}

/// What changed in `fresh` (tasks read now) since `known`: new tasks (created after their List
/// was watched), reopened ones (done / closed → open, or into a "Re-open" status) and tasks
/// newly assigned to `me`. Lists read for the first time only learn their tasks.
pub fn diff(known: &[Known], lists: &[WatchList], fresh: &[Task], me: Option<u64>) -> Vec<Alert> {
    let mut out = Vec::new();
    for t in fresh {
        let Some(list) = lists.iter().find(|l| l.id == t.list.id) else {
            continue;
        };
        if !list.baseline {
            continue;
        }
        let now = known_of(t, me);
        let kind = match known.iter().find(|k| k.id == t.id) {
            None if finished(&now.kind) => None,
            None if t.created.is_some_and(|c| c >= list.since) => Some(AlertKind::New),
            // older than the watch and never seen (beyond what the first read kept)
            None if reopen_name(&now.status) => Some(AlertKind::Reopened),
            None if now.mine => Some(AlertKind::Assigned),
            None => None,
            Some(prev) => {
                let back = finished(&prev.kind) && !finished(&now.kind);
                let renamed = prev.status != now.status && reopen_name(&now.status);
                if back || renamed {
                    Some(AlertKind::Reopened)
                } else if now.mine && !prev.mine && !finished(&now.kind) {
                    Some(AlertKind::Assigned)
                } else {
                    None
                }
            }
        };
        if let Some(kind) = kind {
            out.push(Alert {
                task: t.id.clone(),
                key: t.key(),
                name: t.name.clone(),
                url: t.url.clone(),
                list_id: t.list.id.clone(),
                list: t.list.name.clone(),
                space: t.space.clone(),
                status: t.status.name.clone(),
                kind,
                at: t.updated.unwrap_or(0),
            });
        }
    }
    out
}

/// `GET /team/{team}/task` for the watched Lists, one page: closed ones too (to see them come
/// back), only what was updated after `updated_gt` (None = everything, the first read).
pub fn query_path(
    team: &str,
    lists: &[String],
    mine: Option<u64>,
    updated_gt: Option<i64>,
    page: u32,
) -> String {
    let mut p = vec![
        format!("page={page}"),
        "order_by=updated".to_string(),
        "subtasks=true".to_string(),
        "include_closed=true".to_string(),
    ];
    for l in lists {
        p.push(format!("{}={}", enc("list_ids[]"), enc(l)));
    }
    if let Some(m) = mine {
        p.push(format!("{}={m}", enc("assignees[]")));
    }
    if let Some(t) = updated_gt {
        p.push(format!("date_updated_gt={t}"));
    }
    format!("/team/{}/task?{}", enc(team), p.join("&"))
}

/// One line for the notification / the bell: "2 new tasks in Bugs: SHOP-150 Checkout …".
pub fn summary(alerts: &[Alert]) -> String {
    let count = |k: AlertKind| alerts.iter().filter(|a| a.kind == k).count();
    let (new, back, mine) = (
        count(AlertKind::New),
        count(AlertKind::Reopened),
        count(AlertKind::Assigned),
    );
    let mut parts = Vec::new();
    let plural = |n: usize, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    if new > 0 {
        parts.push(plural(new, "new task", "new tasks"));
    }
    if back > 0 {
        parts.push(plural(back, "task reopened", "tasks reopened"));
    }
    if mine > 0 {
        parts.push(plural(
            mine,
            "task assigned to you",
            "tasks assigned to you",
        ));
    }
    let mut lists: Vec<&str> = alerts.iter().map(|a| a.list.as_str()).collect();
    lists.dedup();
    let place = match lists.as_slice() {
        [one] if !one.is_empty() => format!(" in {one}"),
        _ => String::new(),
    };
    let first = alerts
        .first()
        .map(|a| format!(": {} {}", a.key, a.name))
        .unwrap_or_default();
    format!("ClickUp — {}{place}{first}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::super::{Assignee, Place, Status};
    use super::*;

    fn task(id: &str, status: &str, kind: &str, created: i64, who: &[u64]) -> Task {
        Task {
            id: id.into(),
            name: format!("task {id}"),
            status: Status {
                name: status.into(),
                kind: kind.into(),
                ..Default::default()
            },
            assignees: who
                .iter()
                .map(|w| Assignee {
                    id: *w,
                    ..Default::default()
                })
                .collect(),
            created: Some(created),
            updated: Some(created + 1),
            list: Place {
                id: "l1".into(),
                name: "Bugs".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn watching() -> Watch {
        let mut w = Watch::default();
        w.set("l1", "Bugs", "s1", true, 1_000);
        w
    }

    #[test]
    fn the_first_read_only_learns_the_tasks() {
        let mut w = watching();
        assert!(w.needs_baseline());
        let raised = w.take(
            &[
                task("a", "to do", "open", 500, &[]),
                task("b", "done", "done", 600, &[]),
            ],
            Some(7),
            2_000,
        );
        assert!(raised.is_empty());
        assert!(!w.needs_baseline());
        assert_eq!(w.known.len(), 2);
        assert_eq!(w.since, 2_000);
    }

    #[test]
    fn new_reopened_and_assigned_tasks_raise_alerts() {
        let mut w = watching();
        w.take(
            &[
                task("a", "to do", "open", 500, &[]),
                task("b", "done", "done", 600, &[]),
                task("c", "in progress", "custom", 700, &[3]),
            ],
            Some(7),
            2_000,
        );
        let raised = w.take(
            &[
                // created after the List was watched
                task("n", "to do", "open", 3_000, &[]),
                // done → open again
                task("b", "to do", "open", 600, &[]),
                // now assigned to me
                task("c", "in progress", "custom", 700, &[3, 7]),
                // just edited
                task("a", "to do", "open", 500, &[]),
            ],
            Some(7),
            4_000,
        );
        let kinds: Vec<(&str, AlertKind)> =
            raised.iter().map(|a| (a.task.as_str(), a.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("n", AlertKind::New),
                ("b", AlertKind::Reopened),
                ("c", AlertKind::Assigned)
            ]
        );
        assert_eq!(w.alerts.len(), 3);
        // seen: gone; done again: gone too
        w.seen("n");
        w.take(&[task("b", "done", "done", 600, &[])], Some(7), 5_000);
        let left: Vec<&str> = w.alerts.iter().map(|a| a.task.as_str()).collect();
        assert_eq!(left, ["c"]);
    }

    #[test]
    fn a_re_open_status_counts_as_reopened() {
        assert!(reopen_name("RE-OPEN") && reopen_name("Reopened") && reopen_name("re open"));
        assert!(!reopen_name("open") && !reopen_name("in review"));
        let mut w = watching();
        w.take(
            &[task("a", "ready to test", "custom", 500, &[])],
            None,
            2_000,
        );
        let raised = w.take(&[task("a", "Re-open", "custom", 500, &[])], None, 3_000);
        assert_eq!(raised[0].kind, AlertKind::Reopened);
        // an old task never seen, landing in Re-open
        let raised = w.take(&[task("z", "RE-OPEN", "custom", 10, &[])], None, 4_000);
        assert_eq!(raised[0].kind, AlertKind::Reopened);
        // an old one never seen in a plain status: just learnt
        assert!(w
            .take(&[task("y", "to do", "open", 10, &[])], None, 5_000)
            .is_empty());
    }

    #[test]
    fn unwatching_a_list_drops_its_alerts_and_other_lists_are_ignored() {
        let mut w = watching();
        w.take(&[], None, 2_000);
        let mut other = task("o", "to do", "open", 9_000, &[]);
        other.list.id = "l9".into();
        assert!(w.take(&[other], None, 3_000).is_empty());
        assert_eq!(
            w.take(&[task("n", "to do", "open", 9_000, &[])], None, 4_000)
                .len(),
            1
        );
        w.set("l1", "Bugs", "", false, 5_000);
        assert!(w.alerts.is_empty() && w.lists.is_empty());
    }

    #[test]
    fn query_and_summary() {
        let q = query_path("9001", &["l1".into(), "l2".into()], Some(7), Some(123), 0);
        assert!(q.starts_with("/team/9001/task?page=0&order_by=updated"));
        assert!(q.contains("include_closed=true"));
        assert!(q.contains("list_ids%5B%5D=l1") && q.contains("list_ids%5B%5D=l2"));
        assert!(q.contains("assignees%5B%5D=7") && q.ends_with("date_updated_gt=123"));
        assert!(!query_path("9001", &[], None, None, 1).contains("date_updated_gt"));
        let a = |kind, list: &str| Alert {
            key: "SHOP-1".into(),
            name: "Checkout".into(),
            list: list.into(),
            kind,
            ..Default::default()
        };
        assert_eq!(
            summary(&[a(AlertKind::New, "Bugs"), a(AlertKind::New, "Bugs")]),
            "ClickUp — 2 new tasks in Bugs: SHOP-1 Checkout"
        );
        assert_eq!(
            summary(&[
                a(AlertKind::Reopened, "Bugs"),
                a(AlertKind::Assigned, "Sprint")
            ]),
            "ClickUp — 1 task reopened, 1 task assigned to you: SHOP-1 Checkout"
        );
    }
}
