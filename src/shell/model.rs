//! The pure part of the shell: the WORKSPACES tree (projects → their main checkout + agent
//! chats), the short texts on its rows and in the status bar. No egui, so it's unit-tested.

use crate::agents::overview::{Group, Ws};
use std::path::{Path, PathBuf};

/// A project as the shell knows it: an open tab, or a repository with chats that isn't open.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub path: PathBuf,
    pub name: String,
    /// Index of its tab, when open.
    pub tab: Option<usize>,
    /// Current branch of the main checkout ("" = unknown / not open).
    pub branch: String,
    /// Uncommitted files in the main checkout.
    pub changes: usize,
    /// The active tab.
    pub active: bool,
}

/// One project of the WORKSPACES list.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub project: Project,
    /// Indices into the chats given to [`tree`], newest first; merged chats left out.
    pub chats: Vec<usize>,
    /// Merged chats (counted, not listed).
    pub done: usize,
}

impl Node {
    /// Chats still in play (shown next to the project name).
    pub fn live(&self) -> usize {
        self.chats.len()
    }
}

/// The WORKSPACES list: open projects in tab order, then repositories that only have chats (by
/// name). Chats keep their order (newest first).
pub fn tree(open: &[Project], ws: &[Ws]) -> Vec<Node> {
    let mut nodes: Vec<Node> = open
        .iter()
        .map(|p| Node {
            project: p.clone(),
            chats: Vec::new(),
            done: 0,
        })
        .collect();
    let mut extra: Vec<Node> = Vec::new();
    for (i, w) in ws.iter().enumerate() {
        let node = match nodes
            .iter_mut()
            .position(|n| same(&n.project.path, &w.repo))
        {
            Some(k) => &mut nodes[k],
            None => match extra.iter().position(|n| same(&n.project.path, &w.repo)) {
                Some(k) => &mut extra[k],
                None => {
                    extra.push(Node {
                        project: Project {
                            path: w.repo.clone(),
                            name: name_of(&w.repo),
                            tab: None,
                            branch: String::new(),
                            changes: 0,
                            active: false,
                        },
                        chats: Vec::new(),
                        done: 0,
                    });
                    extra.last_mut().expect("just pushed")
                }
            },
        };
        if w.group == Group::Done {
            node.done += 1;
        } else {
            node.chats.push(i);
        }
    }
    // repositories with only merged chats aren't worth a row
    extra.retain(|n| !n.chats.is_empty());
    extra.sort_by_key(|n| n.project.name.to_lowercase());
    nodes.extend(extra);
    nodes
}

/// Where a jump bar item for a workspace goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Jump {
    /// A project's main checkout (its Source control).
    Main(PathBuf),
    /// An agent chat.
    Chat(PathBuf, u64),
}

/// The workspaces for the jump bar: each project's main checkout, then its live chats
/// (label, hint, target), in WORKSPACES order. Merged chats are left out.
pub fn jump_targets(nodes: &[Node], ws: &[Ws]) -> Vec<(String, String, Jump)> {
    let mut v = Vec::new();
    for n in nodes {
        let p = &n.project;
        let branch = if p.branch.is_empty() {
            String::new()
        } else {
            format!("{} ", p.branch)
        };
        v.push((
            format!("{} — {branch}(you)", p.name),
            p.path.display().to_string(),
            Jump::Main(p.path.clone()),
        ));
        for &i in &n.chats {
            let w = &ws[i];
            v.push((
                format!("{} · {}", p.name, w.title),
                progress_text(w),
                Jump::Chat(w.repo.clone(), w.id),
            ));
        }
    }
    v
}

/// Same repository (a trailing slash doesn't matter).
pub fn same(a: &Path, b: &Path) -> bool {
    a == b || a.components().eq(b.components())
}

/// Folder name of a path.
pub fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string())
}

/// "2:13", "1:02:03".
pub fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The short text on the right of a chat row: step / time when working, "!" when it needs
/// you, "✓" when ready.
pub fn right_text(w: &Ws) -> String {
    match w.group {
        Group::Working => match (w.step, w.secs) {
            (Some((n, m)), _) => format!("{n}/{m}"),
            (None, Some(s)) => clock(s),
            _ => String::new(),
        },
        Group::NeedsYou => "!".into(),
        Group::Ready => "✓".into(),
        Group::Idle | Group::Done => String::new(),
    }
}

/// The line under a chat's title: who works on it and how far it is.
pub fn sub_text(w: &Ws) -> String {
    let mut who = short_name(w.kind).to_string();
    let model = w.model_label();
    if !model.is_empty() {
        who = format!("{who} · {model}");
    }
    let state = progress_text(w);
    if state.is_empty() {
        who
    } else {
        format!("{who} · {state}")
    }
}

/// "Claude", "Codex", "Gemini" … (the agent's name without "Code" / "CLI").
pub fn short_name(k: crate::agents::AgentKind) -> &'static str {
    let n = k.name();
    n.strip_suffix(" Code")
        .or_else(|| n.strip_suffix(" CLI"))
        .unwrap_or(n)
}

/// How far a chat is, in a few words ("step 2/4 · 2:13", "asks: …", "1 file · 2 commits").
pub fn progress_text(w: &Ws) -> String {
    match w.group {
        Group::Working => {
            let mut parts = Vec::new();
            if let Some((n, m)) = w.step {
                parts.push(format!("step {n}/{m}"));
            }
            match w.secs {
                Some(s) => parts.push(clock(s)),
                None if w.terminal => parts.push("in its terminal".into()),
                None => parts.push("working".into()),
            }
            if w.queued > 0 {
                parts.push(format!("{} queued", w.queued));
            }
            parts.join(" · ")
        }
        Group::NeedsYou => w.why.clone(),
        Group::Ready => changes_text(w.files, w.commits),
        Group::Idle => "idle".into(),
        Group::Done => "merged".into(),
    }
}

/// "1 file · 2 commits" (the parts that aren't zero).
pub fn changes_text(files: usize, commits: usize) -> String {
    let plural = |n: usize, one: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {one}s")
        }
    };
    match (files, commits) {
        (0, 0) => "no changes".into(),
        (f, 0) => plural(f, "file"),
        (0, c) => plural(c, "commit"),
        (f, c) => format!("{} · {}", plural(f, "file"), plural(c, "commit")),
    }
}

/// Fraction for a working chat's progress bar (`None` = no steps: an animated bar).
pub fn fraction(w: &Ws) -> Option<f32> {
    let (n, m) = w.step?;
    (m > 0).then(|| (n as f32 / m as f32).clamp(0.0, 1.0))
}

/// How many chats need you / work / wait for review.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub working: usize,
    pub needs: usize,
    pub ready: usize,
}

pub fn counts(ws: &[Ws]) -> Counts {
    let mut c = Counts::default();
    for w in ws {
        match w.group {
            Group::Working => c.working += 1,
            Group::NeedsYou => c.needs += 1,
            Group::Ready => c.ready += 1,
            Group::Idle | Group::Done => {}
        }
    }
    c
}

/// The status bar's agent summary parts ("2 working", "1 needs you", "2 ready"); empty when
/// nothing is going on.
pub fn summary(c: Counts) -> Vec<String> {
    let mut v = Vec::new();
    if c.working > 0 {
        v.push(format!("{} working", c.working));
    }
    if c.needs > 0 {
        v.push(format!("{} needs you", c.needs));
    }
    if c.ready > 0 {
        v.push(format!("{} ready", c.ready));
    }
    v
}

/// Morning / afternoon / evening greeting for the local hour.
pub fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

/// "just now", "5m", "3h", "2d" since `ts` (unix seconds).
pub fn ago(ts: i64, now: i64) -> String {
    let d = (now - ts).max(0);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86_399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn ws(id: u64, repo: &str, group: Group) -> Ws {
        Ws {
            id,
            repo: PathBuf::from(repo),
            title: format!("chat {id}"),
            branch: format!("agent/c{id}"),
            base: "main".into(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: String::new(),
            secs: None,
            step: None,
            files: 0,
            commits: 0,
            cost: 0.0,
            terminal: false,
            queued: 0,
            can_merge: false,
        }
    }

    fn project(path: &str, tab: usize) -> Project {
        Project {
            path: PathBuf::from(path),
            name: name_of(Path::new(path)),
            tab: Some(tab),
            branch: "main".into(),
            changes: 0,
            active: tab == 0,
        }
    }

    #[test]
    fn tree_groups_chats_under_their_project() {
        let open = [project("/r/shop", 0), project("/r/web/", 1)];
        let chats = [
            ws(5, "/r/web", Group::Working),
            ws(4, "/r/shop", Group::NeedsYou),
            ws(3, "/r/mobile", Group::Ready),
            ws(2, "/r/shop", Group::Done),
            ws(1, "/r/old", Group::Done),
            ws(0, "/r/shop", Group::Idle),
        ];
        let t = tree(&open, &chats);
        let names: Vec<&str> = t.iter().map(|n| n.project.name.as_str()).collect();
        assert_eq!(
            names,
            ["shop", "web", "mobile"],
            "open first, then chats-only repos"
        );
        assert_eq!(t[0].chats, [1, 5], "newest first, merged left out");
        assert_eq!(t[0].done, 1);
        assert_eq!(t[1].chats, [0], "a trailing slash is the same repository");
        assert_eq!(t[2].project.tab, None, "not open");
        assert_eq!(t[2].chats, [2]);
        assert!(
            !names.contains(&"old"),
            "a repository with only merged chats has no row"
        );
    }

    #[test]
    fn jump_targets_list_main_checkouts_then_chats() {
        let open = [project("/r/shop", 0)];
        let mut chats = vec![
            ws(2, "/r/shop", Group::Ready),
            ws(1, "/r/shop", Group::Done),
            ws(3, "/r/api", Group::Working),
        ];
        chats[0].files = 2;
        let nodes = tree(&open, &chats);
        let t = jump_targets(&nodes, &chats);
        let labels: Vec<&str> = t.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(
            labels,
            [
                "shop — main (you)",
                "shop · chat 2",
                "api — (you)",
                "api · chat 3"
            ]
        );
        assert_eq!(t[0].2, Jump::Main(PathBuf::from("/r/shop")));
        assert_eq!(t[1].2, Jump::Chat(PathBuf::from("/r/shop"), 2));
        assert_eq!(t[1].1, "2 files");
        assert_eq!(
            t[2].2,
            Jump::Main(PathBuf::from("/r/api")),
            "not open: opens it"
        );
    }

    #[test]
    fn row_texts() {
        let mut w = ws(1, "/r", Group::Working);
        w.secs = Some(133);
        assert_eq!(right_text(&w), "2:13");
        assert_eq!(sub_text(&w), "Claude · 2:13");
        w.step = Some((2, 4));
        w.model = "claude-opus-5-5".into();
        assert_eq!(right_text(&w), "2/4");
        assert_eq!(sub_text(&w), "Claude · Opus 5.5 · step 2/4 · 2:13");
        assert_eq!(fraction(&w), Some(0.5));
        w.secs = None;
        w.terminal = true;
        w.step = None;
        assert_eq!(progress_text(&w), "in its terminal");
        assert_eq!(fraction(&w), None);
        let mut r = ws(2, "/r", Group::Ready);
        r.files = 1;
        r.commits = 2;
        assert_eq!(right_text(&r), "✓");
        assert_eq!(progress_text(&r), "1 file · 2 commits");
        let mut n = ws(3, "/r", Group::NeedsYou);
        n.why = "asks: Bash".into();
        assert_eq!(right_text(&n), "!");
        assert_eq!(progress_text(&n), "asks: Bash");
        assert_eq!(changes_text(0, 0), "no changes");
        assert_eq!(changes_text(3, 0), "3 files");
        assert_eq!(changes_text(0, 1), "1 commit");
    }

    #[test]
    fn counts_and_summary() {
        let chats = [
            ws(1, "/a", Group::Working),
            ws(2, "/a", Group::Working),
            ws(3, "/b", Group::NeedsYou),
            ws(4, "/b", Group::Ready),
            ws(5, "/b", Group::Idle),
            ws(6, "/b", Group::Done),
        ];
        let c = counts(&chats);
        assert_eq!(
            c,
            Counts {
                working: 2,
                needs: 1,
                ready: 1
            }
        );
        assert_eq!(summary(c), ["2 working", "1 needs you", "1 ready"]);
        assert!(summary(Counts::default()).is_empty());
    }

    #[test]
    fn clocks_greetings_and_ages() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(59), "0:59");
        assert_eq!(clock(760), "12:40");
        assert_eq!(clock(3723), "1:02:03");
        assert_eq!(greeting(8), "Good morning");
        assert_eq!(greeting(14), "Good afternoon");
        assert_eq!(greeting(23), "Good evening");
        assert_eq!(greeting(2), "Good evening");
        assert_eq!(ago(100, 110), "just now");
        assert_eq!(ago(0, 300), "5m");
        assert_eq!(ago(0, 7200), "2h");
        assert_eq!(ago(0, 3 * 86_400), "3d");
    }
}
