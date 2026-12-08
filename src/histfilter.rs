//! History filters and branch visibility (like GitKraken / Fork): hide, solo or pin branches in
//! the graph (eye button / right-click in the sidebar, remembered per repository), the All
//! branches / Current branch scope, first-parent only, and author / date / path filters with
//! pills that say what is filtered.
//!
//! [`load`] runs on the history thread: the revwalk starts only from the visible refs, and when
//! commit filters skip commits, the parents of the shown ones are rewritten to their nearest shown
//! ancestors (like `git log --graph -- <path>`), so the graph stays connected. The pinned
//! branch's first-parent chain goes to lane 0 ([`graph::layout_pinned`]). Everything is linear in
//! the number of commits walked.

use crate::app::RepoTab;
use crate::git::{CommitInfo, Repo};
use crate::graph::{self, GraphRow};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};
use git2::{BranchType, Oid, ReferenceType, Repository, Sort};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Commits walked at most when commit filters skip most of them.
const MAX_WALK: usize = 300_000;
/// A date-filtered walk stops after this many commits in a row older than `since`.
const SINCE_SLOP: usize = 1_000;
/// Rewritten parents kept per commit (a merge of many filtered-out branches).
const MAX_PARENTS: usize = 8;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// What is remembered per repository.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Prefs {
    /// Full ref names (`refs/heads/x`, `refs/remotes/origin/x`, `refs/tags/v1`) left out.
    #[serde(default)]
    pub hidden: BTreeSet<String>,
    /// Only this branch (and its upstream).
    #[serde(default)]
    pub solo: Option<String>,
    /// This branch's first-parent chain always takes lane 0.
    #[serde(default)]
    pub pinned: Option<String>,
    /// Only the checked-out branch (and its upstream).
    #[serde(default)]
    pub current_only: bool,
    #[serde(default)]
    pub first_parent: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dates {
    #[default]
    Any,
    /// The last n days.
    Days(u32),
    /// Unix seconds; either end may be open.
    Range(Option<i64>, Option<i64>),
}

/// The History filters of one tab: the remembered [`Prefs`] plus this session's commit filters.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub prefs: Prefs,
    /// Author name or email (case-insensitive, whole).
    pub author: Option<String>,
    pub dates: Dates,
    /// File or folder, relative to the repository root.
    pub path: Option<String>,
    author_query: String,
    since_text: String,
    until_text: String,
    path_text: String,
    date_error: Option<String>,
    /// Authors of the list (name, commits), most active first, and what it was counted from.
    authors: Vec<(String, usize)>,
    authors_key: Option<(usize, Option<Oid>)>,
    /// Dev only: open the Filters popup once (`FOXGIT_DEMO=graphfilter:popup`).
    #[cfg(debug_assertions)]
    demo_popup: bool,
}

/// What the history thread needs (a snapshot of [`Filter`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub hidden: Vec<String>,
    pub solo: Option<String>,
    pub current_only: bool,
    pub first_parent: bool,
    pub pinned: Option<String>,
    pub author: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub path: Option<String>,
}

impl Query {
    /// Starts from some refs only.
    fn picks_tips(&self) -> bool {
        !self.hidden.is_empty() || self.solo.is_some() || self.current_only
    }

    /// Skips commits (their children's parents get rewritten).
    fn picks_commits(&self) -> bool {
        self.author.is_some() || self.since.is_some() || self.until.is_some() || self.path.is_some()
    }
}

impl Filter {
    /// The filters of a repository as remembered (see [`set_saved`]).
    pub fn for_repo(path: &Path) -> Self {
        let prefs = SAVED
            .lock()
            .ok()
            .and_then(|m| m.as_ref().and_then(|m| m.get(path).cloned()))
            .unwrap_or_default();
        Self {
            prefs,
            ..Default::default()
        }
    }

    pub fn query(&self) -> Query {
        let now = chrono::Utc::now().timestamp();
        let (since, until) = match self.dates {
            Dates::Any => (None, None),
            Dates::Days(n) => (Some(now - n as i64 * 86_400), None),
            Dates::Range(a, b) => (a, b),
        };
        Query {
            hidden: self.prefs.hidden.iter().cloned().collect(),
            solo: self.prefs.solo.clone(),
            current_only: self.prefs.current_only,
            first_parent: self.prefs.first_parent,
            pinned: self.prefs.pinned.clone(),
            author: self.author.clone(),
            since,
            until,
            path: self.path.clone(),
        }
    }

    /// Number of author / date / path filters set (the Filters button's badge).
    pub fn commit_filters(&self) -> usize {
        usize::from(self.author.is_some())
            + usize::from(self.dates != Dates::Any)
            + usize::from(self.path.is_some())
    }

    /// Anything that hides commits (not the pin, which only moves lanes).
    pub fn active(&self) -> bool {
        let p = &self.prefs;
        self.commit_filters() > 0
            || !p.hidden.is_empty()
            || p.solo.is_some()
            || p.current_only
            || p.first_parent
    }

    /// Clear everything that hides commits (the pin stays).
    pub fn clear(&mut self) {
        let pinned = self.prefs.pinned.take();
        self.prefs = Prefs {
            pinned,
            ..Default::default()
        };
        self.author = None;
        self.dates = Dates::Any;
        self.path = None;
        self.path_text.clear();
        self.since_text.clear();
        self.until_text.clear();
        self.date_error = None;
    }
}

// Remembered filters of every repository (the app loads / saves them with its state).
static SAVED: Mutex<Option<HashMap<PathBuf, Prefs>>> = Mutex::new(None);

/// Filters remembered from last time (call before opening tabs).
pub fn set_saved(list: Vec<(PathBuf, Prefs)>) {
    if let Ok(mut m) = SAVED.lock() {
        *m = Some(list.into_iter().collect());
    }
}

/// What to save: every repository with something set.
pub fn saved() -> Vec<(PathBuf, Prefs)> {
    let mut v: Vec<(PathBuf, Prefs)> = SAVED
        .lock()
        .ok()
        .and_then(|m| m.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, p)| *p != Prefs::default())
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn remember(path: &Path, prefs: &Prefs) {
    if let Ok(mut m) = SAVED.lock() {
        m.get_or_insert_with(HashMap::new)
            .insert(path.to_path_buf(), prefs.clone());
    }
}

// ---------------------------------------------------------------------------
// Loading (history thread)
// ---------------------------------------------------------------------------

/// Load up to `limit` commits for the graph as `q` says, with their graph rows.
pub fn load(
    repo: &Repo,
    q: &Query,
    limit: usize,
) -> Result<(Vec<CommitInfo>, Vec<GraphRow>), String> {
    let (commits, parents, pinned) = if q.picks_tips() || q.picks_commits() || q.first_parent {
        walk(&repo.repo, q, limit)?
    } else {
        // the plain, fast path: every ref
        let commits = repo.commits(limit)?;
        let parents: Vec<Vec<Oid>> = commits.iter().map(|c| c.parents.clone()).collect();
        let pinned = match pin_tip(&repo.repo, q) {
            Some(tip) => {
                let index: HashMap<Oid, usize> = commits
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.oid, i))
                    .collect();
                chain(&index, |i| commits[i].parents.first().copied(), tip)
            }
            None => HashSet::new(),
        };
        (commits, parents, pinned)
    };
    let input: Vec<(Oid, Vec<Oid>)> = commits.iter().map(|c| c.oid).zip(parents).collect();
    let rows = if pinned.is_empty() {
        graph::layout(&input)
    } else {
        graph::layout_pinned(&input, &pinned)
    };
    Ok((commits, rows))
}

fn pin_tip(repo: &Repository, q: &Query) -> Option<Oid> {
    let name = q.pinned.as_deref()?;
    let r = repo.find_reference(name).ok()?;
    r.peel_to_commit().ok().map(|c| c.id())
}

/// The first-parent chain from `tip` through the indexed commits.
fn chain(
    index: &HashMap<Oid, usize>,
    first_parent: impl Fn(usize) -> Option<Oid>,
    tip: Oid,
) -> HashSet<Oid> {
    let mut out = HashSet::new();
    let mut cur = Some(tip);
    while let Some(o) = cur {
        let Some(&i) = index.get(&o) else { break };
        if !out.insert(o) {
            break;
        }
        cur = first_parent(i);
    }
    out
}

/// Where the walk starts.
fn tips(repo: &Repository, q: &Query) -> Vec<Oid> {
    let commit_of = |name: &str| {
        repo.find_reference(name)
            .ok()
            .and_then(|r| r.peel_to_commit().ok())
            .map(|c| c.id())
    };
    let with_upstream = |name: &str| -> Vec<Oid> {
        let mut v: Vec<Oid> = commit_of(name).into_iter().collect();
        if let Some(short) = name.strip_prefix("refs/heads/") {
            if let Some(t) = repo
                .find_branch(short, BranchType::Local)
                .ok()
                .and_then(|b| b.upstream().ok())
                .and_then(|u| u.get().target())
            {
                v.push(t);
            }
        }
        v
    };
    if let Some(solo) = &q.solo {
        let v = with_upstream(solo);
        if !v.is_empty() {
            return v;
        }
        // the soloed branch is gone: show everything else rather than nothing
    }
    if q.current_only {
        if let Ok(h) = repo.head() {
            if h.is_branch() {
                if let Ok(name) = h.name() {
                    return with_upstream(name);
                }
            }
            return h.target().into_iter().collect();
        }
        return Vec::new();
    }
    let hidden: HashSet<&str> = q.hidden.iter().map(String::as_str).collect();
    // the checked-out commit is always there
    let mut v: Vec<Oid> = repo
        .head()
        .ok()
        .and_then(|h| h.target())
        .into_iter()
        .collect();
    if let Ok(refs) = repo.references() {
        for r in refs.flatten() {
            let Ok(name) = r.name() else { continue };
            let wanted = name.starts_with("refs/heads/")
                || name.starts_with("refs/remotes/")
                || name.starts_with("refs/tags/");
            // `origin/HEAD` would bring a hidden `origin/main` back
            if !wanted || hidden.contains(name) || r.kind() == Some(ReferenceType::Symbolic) {
                continue;
            }
            if let Ok(c) = r.peel_to_commit() {
                v.push(c.id());
            }
        }
    }
    v
}

struct Node {
    oid: Oid,
    parents: Vec<Oid>,
    shown: bool,
}

type Walked = (Vec<CommitInfo>, Vec<Vec<Oid>>, HashSet<Oid>);

/// The filtered walk: shown commits, their (rewritten) graph parents, the pinned ones.
fn walk(repo: &Repository, q: &Query, limit: usize) -> Result<Walked, String> {
    let e = |e: git2::Error| e.message().to_string();
    let mut walk = repo.revwalk().map_err(e)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(e)?;
    if q.first_parent {
        walk.simplify_first_parent().map_err(e)?;
    }
    for t in tips(repo, q) {
        let _ = walk.push(t);
    }
    let author = q.author.as_deref().map(str::to_lowercase);
    let path = q.path.as_deref().map(Path::new);
    let mut nodes: Vec<Node> = Vec::new();
    let mut infos = Vec::new();
    let mut older_run = 0usize;
    for oid in walk.flatten().take(MAX_WALK) {
        let Ok(c) = repo.find_commit(oid) else {
            continue;
        };
        let mut parents: Vec<Oid> = c.parent_ids().collect();
        if q.first_parent {
            parents.truncate(1);
        }
        let when = c.author().when().seconds();
        if let Some(s) = q.since {
            older_run = if when < s { older_run + 1 } else { 0 };
            if older_run > SINCE_SLOP {
                break;
            }
        }
        let shown = q.since.is_none_or(|s| when >= s)
            && q.until.is_none_or(|u| when <= u)
            && author.as_deref().is_none_or(|a| by_author(&c, a))
            && path.is_none_or(|p| touches(repo, &c, &parents, p));
        if shown {
            infos.push(info(&c));
        }
        nodes.push(Node {
            oid,
            parents,
            shown,
        });
        if infos.len() >= limit {
            break;
        }
    }

    let index: HashMap<Oid, usize> = nodes.iter().enumerate().map(|(i, n)| (n.oid, i)).collect();
    let pinned: HashSet<Oid> = match pin_tip(repo, q) {
        Some(tip) => chain(&index, |i| nodes[i].parents.first().copied(), tip)
            .into_iter()
            .filter(|o| index.get(o).is_some_and(|&i| nodes[i].shown))
            .collect(),
        None => HashSet::new(),
    };
    let parents = if q.picks_commits() {
        rewrite_parents(&nodes, &index)
    } else {
        nodes.into_iter().map(|n| n.parents).collect()
    };
    Ok((infos, parents, pinned))
}

/// Graph parents of the shown nodes: a parent that is filtered out is replaced by its own
/// (rewritten) parents, so lines run to the nearest shown ancestors. Nodes come children first,
/// so walking backwards every parent is done before its children.
fn rewrite_parents(nodes: &[Node], index: &HashMap<Oid, usize>) -> Vec<Vec<Oid>> {
    let mut rewritten: Vec<Vec<Oid>> = vec![Vec::new(); nodes.len()];
    for i in (0..nodes.len()).rev() {
        let mut out: Vec<Oid> = Vec::new();
        let add = |o: Oid, out: &mut Vec<Oid>| {
            if !out.contains(&o) && out.len() < MAX_PARENTS {
                out.push(o);
            }
        };
        for p in &nodes[i].parents {
            match index.get(p) {
                Some(&j) if j > i && !nodes[j].shown => {
                    for o in &rewritten[j] {
                        add(*o, &mut out);
                    }
                }
                Some(&j) if j <= i => {}
                // shown, or beyond the walk (the line runs off the bottom like unfiltered)
                _ => add(*p, &mut out),
            }
        }
        rewritten[i] = out;
    }
    nodes
        .iter()
        .zip(rewritten)
        .filter(|(n, _)| n.shown)
        .map(|(_, r)| r)
        .collect()
}

fn by_author(c: &git2::Commit, who: &str) -> bool {
    let a = c.author();
    a.name().is_ok_and(|n| n.to_lowercase() == who)
        || a.email().is_ok_and(|m| m.to_lowercase() == who)
}

/// Did `c` change `path` (a file or a folder)? Like `git log -- <path>`: a merge counts only when
/// it differs from every parent.
fn touches(repo: &Repository, c: &git2::Commit, parents: &[Oid], path: &Path) -> bool {
    let entry = |t: Option<git2::Tree>| t.and_then(|t| t.get_path(path).ok().map(|e| e.id()));
    let mine = entry(c.tree().ok());
    if parents.is_empty() {
        return mine.is_some();
    }
    parents.iter().all(|p| {
        let theirs = entry(repo.find_commit(*p).ok().and_then(|pc| pc.tree().ok()));
        theirs != mine
    })
}

fn info(c: &git2::Commit) -> CommitInfo {
    let oid = c.id();
    let author = c.author();
    let committer = c.committer();
    let message = c.message().unwrap_or("").to_string();
    let summary = message.lines().next().unwrap_or("").to_string();
    CommitInfo {
        oid,
        short: oid.to_string()[..7].to_string(),
        summary,
        message,
        author: author.name().unwrap_or("").to_string(),
        email: author.email().unwrap_or("").to_string(),
        committer: committer.name().unwrap_or("").to_string(),
        time: author.when().seconds(),
        offset_min: author.when().offset_minutes(),
        parents: c.parent_ids().collect(),
    }
}

/// `src/`, `./src`, `/src/` → `src`; nothing → `None`.
pub fn clean_path(p: &str) -> Option<String> {
    let mut s = p.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    let s = s.trim_matches('/').to_string();
    (!s.is_empty() && s != ".").then_some(s)
}

/// `YYYY-MM-DD` → unix seconds at the start (or end) of that local day.
pub fn parse_day(s: &str, end: bool) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()?;
    let t = if end {
        d.and_hms_opt(23, 59, 59)?
    } else {
        d.and_hms_opt(0, 0, 0)?
    };
    t.and_local_timezone(chrono::Local)
        .earliest()
        .map(|t| t.timestamp())
}

fn day_text(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// Authors of `commits`, most commits first.
fn count_authors(commits: &[CommitInfo]) -> Vec<(String, usize)> {
    let mut m: HashMap<&str, usize> = HashMap::new();
    for c in commits {
        *m.entry(c.author.as_str()).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = m
        .into_iter()
        .filter(|(a, _)| !a.is_empty())
        .map(|(a, n)| (a.to_string(), n))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

// ---------------------------------------------------------------------------
// Branch visibility (sidebar)
// ---------------------------------------------------------------------------

/// A visibility change asked from the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub enum Vis {
    /// Hide / show a ref.
    Toggle(String),
    Solo(String),
    Unsolo,
    Pin(String),
    Unpin,
    /// Every branch again (hidden, solo and current-only off).
    ShowAll,
}

fn upstream_of(tab: &RepoTab, full: &str) -> Option<String> {
    let short = full.strip_prefix("refs/heads/")?;
    tab.refs
        .locals
        .iter()
        .find(|b| b.name == short)
        .and_then(|b| b.upstream.as_ref())
        .map(|u| format!("refs/remotes/{u}"))
}

fn head_ref(tab: &RepoTab) -> Option<String> {
    tab.head_branch().map(|b| format!("refs/heads/{}", b.name))
}

/// Is this ref's history in the graph (for dimming its sidebar row)?
pub fn visible(tab: &RepoTab, full: &str) -> bool {
    let p = &tab.hist.prefs;
    let only = if let Some(s) = &p.solo {
        Some(s.clone())
    } else if p.current_only {
        head_ref(tab)
    } else {
        None
    };
    match only {
        Some(o) => full == o || upstream_of(tab, &o).as_deref() == Some(full),
        None => !p.hidden.contains(full) || head_ref(tab).as_deref() == Some(full),
    }
}

/// Right-click menu items for a branch / tag row.
pub fn ref_menu(ui: &mut egui::Ui, tab: &RepoTab, full: &str, out: &mut Option<Vis>) {
    let p = &tab.hist.prefs;
    let is_head = head_ref(tab).as_deref() == Some(full);
    let branch = !full.starts_with("refs/tags/");
    ui.separator();
    let hidden = p.hidden.contains(full);
    let r = ui.add_enabled(
        !is_head || hidden,
        egui::Button::new(if hidden {
            "Show in graph"
        } else {
            "Hide in graph"
        }),
    );
    let r = if is_head {
        r.on_disabled_hover_text("The checked-out branch is always in the graph")
    } else {
        r
    };
    if r.clicked() {
        *out = Some(Vis::Toggle(full.to_string()));
        ui.close();
    }
    if branch {
        if p.solo.as_deref() == Some(full) {
            if ui.button("Stop solo — show all branches").clicked() {
                *out = Some(Vis::Unsolo);
                ui.close();
            }
        } else if ui
            .button("Solo in graph")
            .on_hover_text("Show only this branch (and its upstream)")
            .clicked()
        {
            *out = Some(Vis::Solo(full.to_string()));
            ui.close();
        }
        if p.pinned.as_deref() == Some(full) {
            if ui.button("Unpin from the left").clicked() {
                *out = Some(Vis::Unpin);
                ui.close();
            }
        } else if ui
            .button("Pin to the left")
            .on_hover_text("This branch's main line always takes the graph's first lane")
            .clicked()
        {
            *out = Some(Vis::Pin(full.to_string()));
            ui.close();
        }
    }
    let narrowed = !p.hidden.is_empty() || p.solo.is_some() || p.current_only;
    if narrowed && ui.button("Show all branches").clicked() {
        *out = Some(Vis::ShowAll);
        ui.close();
    }
}

/// Eye button at the right end of a sidebar row: shown on hover, and always (crossed) for a
/// hidden ref; a solo / pin marker sits next to it.
pub fn eye(ui: &mut egui::Ui, row: &egui::Response, tab: &RepoTab, full: &str) -> Option<Vis> {
    let p = &tab.hist.prefs;
    let shown = visible(tab, full);
    let solo = p.solo.as_deref() == Some(full);
    let pinned = p.pinned.as_deref() == Some(full);
    let is_head = head_ref(tab).as_deref() == Some(full);
    let rect = row.rect;
    let eye_rect =
        Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(24.0, 20.0));
    let id = ui.scope_id().with(("graph_eye", full));
    let hot = row.hovered()
        || ui.rect_contains_pointer(eye_rect)
        || (ui.rect_contains_pointer(rect) && !egui::DragAndDrop::has_any_payload(ui.ctx()));
    let pal = pal(ui);
    let mut markers = 0.0;
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let bg = if row.hovered() { pal.hover } else { pal.mantle };
    let mut out = None;
    if hot || !shown {
        let resp = ui.interact(eye_rect, id, Sense::click());
        painter.rect_filled(eye_rect.expand2(vec2(3.0, -1.0)), 5.0, bg);
        if resp.hovered() && !is_head {
            painter.rect_filled(eye_rect, 5.0, pal.surface1);
        }
        let color = if is_head {
            pal.faint.gamma_multiply(0.5)
        } else if resp.hovered() {
            pal.text_strong
        } else if shown {
            pal.subtext
        } else {
            pal.faint
        };
        paint_eye(
            &painter,
            eye_rect.center(),
            color,
            !shown,
            if resp.hovered() { pal.surface1 } else { bg },
        );
        let tip = if is_head && shown {
            "The checked-out branch is always in the graph".to_string()
        } else if p.solo.is_some() || (p.current_only && !shown) {
            "Show all branches again".to_string()
        } else if shown {
            "Hide in graph".to_string()
        } else {
            "Show in graph".to_string()
        };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() && !(is_head && shown) {
            out = Some(if p.solo.is_some() || (p.current_only && !shown) {
                Vis::ShowAll
            } else {
                Vis::Toggle(full.to_string())
            });
        }
        markers += 26.0;
    }
    for (on, icon, tip) in [
        (solo, "solo", "Solo — only this branch is in the graph"),
        (pinned, "pin", "Pinned to the graph's left lane"),
    ] {
        if !on {
            continue;
        }
        let c = pos2(rect.right() - 15.0 - markers, rect.center().y);
        let r = Rect::from_center_size(c, vec2(18.0, 18.0));
        painter.rect_filled(r.expand2(vec2(2.0, -1.0)), 4.0, bg);
        if icon == "solo" {
            painter.circle_stroke(c, 5.0, Stroke::new(1.4, pal.accent_hover));
            painter.circle_filled(c, 2.2, pal.accent_hover);
        } else {
            paint_pin(&painter, c, pal.orange);
        }
        ui.interact(r, id.with(icon), Sense::hover())
            .on_hover_text(tip);
        markers += 20.0;
    }
    out
}

/// An eye drawn with strokes (no font needed); `crossed` adds a slash.
pub fn paint_eye(
    painter: &egui::Painter,
    c: egui::Pos2,
    color: Color32,
    crossed: bool,
    bg: Color32,
) {
    let (w, h) = (6.5, 4.0);
    let stroke = Stroke::new(1.3, color);
    for dy in [-h * 2.0, h * 2.0] {
        painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
            [c - vec2(w, 0.0), c + vec2(0.0, dy), c + vec2(w, 0.0)],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    }
    painter.circle_filled(c, 1.9, color);
    if crossed {
        let a = c + vec2(-6.0, -5.0);
        let b = c + vec2(6.0, 5.0);
        painter.line_segment([a, b], Stroke::new(3.2, bg));
        painter.line_segment([a, b], Stroke::new(1.3, color));
    }
}

/// A push pin drawn with shapes.
fn paint_pin(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    painter.circle_filled(c + vec2(1.5, -2.5), 3.4, color);
    painter.line_segment(
        [c + vec2(0.5, -1.0), c + vec2(-4.0, 4.5)],
        Stroke::new(1.5, color),
    );
}

/// "Show all branches" row at the top of the sidebar's branches while some are hidden.
pub fn show_all_row(ui: &mut egui::Ui, tab: &mut RepoTab) {
    let p = &tab.hist.prefs;
    let n_hidden = p.hidden.len();
    if n_hidden == 0 && p.solo.is_none() && !p.current_only {
        return;
    }
    let text = if let Some(s) = &p.solo {
        format!("Solo: {} — show all", short_ref(s))
    } else if p.current_only {
        "Current branch only — show all".to_string()
    } else {
        format!("{n_hidden} hidden — show all branches")
    };
    let pl = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        6.0,
        if resp.hovered() {
            theme::alpha(pl.accent, 0.22)
        } else {
            theme::alpha(pl.accent, 0.12)
        },
    );
    paint_eye(
        painter,
        pos2(rect.left() + 16.0, rect.center().y),
        pl.accent_hover,
        false,
        pl.mantle,
    );
    let clip = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top()), rect.right_bottom());
    painter.with_clip_rect(clip.intersect(ui.clip_rect())).text(
        pos2(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(12.5),
        pl.accent_hover,
    );
    let names: Vec<&str> = p.hidden.iter().map(|s| short_ref(s)).collect();
    let resp = if names.is_empty() {
        resp
    } else {
        resp.on_hover_text(format!("Hidden in the graph:\n{}", names.join("\n")))
    };
    if resp.clicked() {
        apply(tab, Vis::ShowAll, ui.ctx());
    }
    ui.add_space(2.0);
}

/// `refs/heads/x` → `x`, `refs/remotes/origin/x` → `origin/x`, `refs/tags/v1` → `v1`.
pub fn short_ref(full: &str) -> &str {
    full.strip_prefix("refs/heads/")
        .or_else(|| full.strip_prefix("refs/remotes/"))
        .or_else(|| full.strip_prefix("refs/tags/"))
        .unwrap_or(full)
}

/// Apply a visibility change: remember it for the repository and reload the graph.
pub fn apply(tab: &mut RepoTab, v: Vis, ctx: &egui::Context) {
    let p = &mut tab.hist.prefs;
    match v {
        Vis::Toggle(r) => {
            if !p.hidden.remove(&r) {
                if p.solo.as_deref() == Some(r.as_str()) {
                    p.solo = None;
                }
                p.hidden.insert(r);
            }
        }
        Vis::Solo(r) => {
            p.hidden.remove(&r);
            p.solo = Some(r);
            p.current_only = false;
        }
        Vis::Unsolo => p.solo = None,
        Vis::Pin(r) => {
            p.hidden.remove(&r);
            p.pinned = Some(r);
        }
        Vis::Unpin => p.pinned = None,
        Vis::ShowAll => {
            p.hidden.clear();
            p.solo = None;
            p.current_only = false;
        }
    }
    reload(tab, ctx);
}

fn reload(tab: &mut RepoTab, ctx: &egui::Context) {
    remember(&tab.path, &tab.hist.prefs);
    tab.start_history_load(Some(ctx));
}

/// Forget a solo / pin whose branch is gone (deleted or renamed elsewhere).
fn prune(tab: &mut RepoTab, ctx: &egui::Context) {
    if tab.is_loading() || tab.refs.head_oid.is_none() {
        return;
    }
    let exists = |full: &str| {
        let short = short_ref(full);
        if full.starts_with("refs/heads/") {
            tab.refs.locals.iter().any(|b| b.name == short)
        } else if full.starts_with("refs/remotes/") {
            tab.refs.remotes.iter().any(|b| b.name == short)
        } else {
            tab.refs.tags.iter().any(|t| t.0 == short)
        }
    };
    let p = &tab.hist.prefs;
    let solo_gone = p.solo.as_deref().is_some_and(|s| !exists(s));
    let pin_gone = p.pinned.as_deref().is_some_and(|s| !exists(s));
    // a deleted branch's eye shouldn't hide a new branch of the same name later
    let stale: Vec<String> = p.hidden.iter().filter(|h| !exists(h)).cloned().collect();
    if !stale.is_empty() {
        for s in &stale {
            tab.hist.prefs.hidden.remove(s);
        }
        remember(&tab.path, &tab.hist.prefs);
    }
    if solo_gone || pin_gone {
        let p = &mut tab.hist.prefs;
        if solo_gone {
            p.solo = None;
        }
        if pin_gone {
            p.pinned = None;
        }
        reload(tab, ctx);
    }
}

// ---------------------------------------------------------------------------
// History toolbar: scope, first-parent, Filters popup, pills
// ---------------------------------------------------------------------------

/// Room the toolbar needs to show the scope and first-parent toggles next to Filters.
const WIDE: f32 = 420.0;

/// Right end of the History search row: All branches / Current, First-parent, Filters.
pub fn toolbar(ui: &mut egui::Ui, tab: &mut RepoTab) {
    prune(tab, ui.ctx());
    let mut changed = false;
    // a stable id: the spinner before it comes and goes, which would close the Filters popup
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let id = egui::Id::unique(("hist_filter_bar", tab.id));
    ui.scope_builder(egui::UiBuilder::new().scope_id(id).layout(layout), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // narrow: the scope and first-parent toggles live in the Filters popup only
        let room = ui.available_width();
        let n = tab.hist.commit_filters()
            + if room < WIDE {
                usize::from(tab.hist.prefs.first_parent) + usize::from(tab.hist.prefs.current_only)
            } else {
                0
            };
        let r = theme::ghost_button(ui, "", "Filters", n, n > 0)
            .on_hover_text("Filter the history by branch scope, author, date or path");
        #[cfg(debug_assertions)]
        if std::mem::take(&mut tab.hist.demo_popup) {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&r));
        }
        egui::Popup::menu(&r)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                changed |= filter_popup(ui, tab);
            });
        if room < WIDE {
            return;
        }
        let fp = tab.hist.prefs.first_parent;
        if theme::ghost_button(ui, if fp { "✔" } else { "" }, "First-parent", 0, fp)
            .on_hover_text("Only the first parent of merges: the main line of each branch")
            .clicked()
        {
            tab.hist.prefs.first_parent = !fp;
            changed = true;
        }
        let mut idx = usize::from(tab.hist.prefs.current_only);
        if theme::segmented(ui, &["All branches", "Current"], &mut idx) {
            tab.hist.prefs.current_only = idx == 1;
            if idx == 1 {
                tab.hist.prefs.solo = None;
            }
            changed = true;
        }
    });
    if changed {
        reload(tab, ui.ctx());
    }
}

fn filter_popup(ui: &mut egui::Ui, tab: &mut RepoTab) -> bool {
    let pl = pal(ui);
    let mut changed = false;
    ui.set_width(300.0);
    let heading = |ui: &mut egui::Ui, t: &str| {
        ui.add_space(4.0);
        ui.label(RichText::new(t).small().strong().color(pl.faint));
    };
    heading(ui, "BRANCHES");
    ui.horizontal(|ui| {
        let p = &mut tab.hist.prefs;
        let mut idx = usize::from(p.current_only);
        if ui
            .push_id("hist_scope_popup", |ui| {
                theme::segmented(ui, &["All branches", "Current"], &mut idx)
            })
            .inner
        {
            p.current_only = idx == 1;
            if idx == 1 {
                p.solo = None;
            }
            changed = true;
        }
        if ui
            .checkbox(&mut p.first_parent, "First-parent")
            .on_hover_text("Only the first parent of merges: the main line of each branch")
            .changed()
        {
            changed = true;
        }
    });

    // authors from the list as loaded without an author filter
    let f = &mut tab.hist;
    if f.author.is_none() {
        let key = (tab.commits.len(), tab.commits.first().map(|c| c.oid));
        if f.authors_key != Some(key) {
            f.authors = count_authors(&tab.commits);
            f.authors_key = Some(key);
        }
    }

    heading(ui, "AUTHOR");
    ui.add(
        egui::TextEdit::singleline(&mut f.author_query)
            .hint_text("🔍  Find an author")
            .desired_width(f32::INFINITY),
    );
    let q = f.author_query.trim().to_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("hist_authors")
        .max_height(170.0)
        .show(ui, |ui| {
            if ui.selectable_label(f.author.is_none(), "Anyone").clicked() && f.author.is_some() {
                f.author = None;
                changed = true;
            }
            let picked = f.author.clone();
            let mut list: Vec<(String, usize)> = f
                .authors
                .iter()
                .filter(|(a, _)| q.is_empty() || a.to_lowercase().contains(&q))
                .take(200)
                .cloned()
                .collect();
            if let Some(a) = &picked {
                if !list.iter().any(|(x, _)| x == a) {
                    list.insert(0, (a.clone(), 0));
                }
            }
            for (a, n) in list {
                let on = picked.as_deref() == Some(a.as_str());
                let label = if n > 0 {
                    format!("{a}   ·  {n}")
                } else {
                    a.clone()
                };
                if ui.selectable_label(on, label).clicked() {
                    f.author = if on { None } else { Some(a) };
                    changed = true;
                }
            }
            if f.authors.is_empty() {
                ui.label(RichText::new("No commits loaded").color(pl.faint));
            }
        });

    heading(ui, "DATE");
    let presets = [
        (Dates::Any, "Any"),
        (Dates::Days(7), "7 days"),
        (Dates::Days(30), "30 days"),
        (Dates::Days(365), "1 year"),
    ];
    let mut idx = presets
        .iter()
        .position(|(d, _)| *d == f.dates)
        .unwrap_or(presets.len());
    let labels: Vec<&str> = presets.iter().map(|p| p.1).chain(["Custom"]).collect();
    if theme::segmented(ui, &labels, &mut idx) {
        if let Some((d, _)) = presets.get(idx) {
            f.dates = *d;
            f.date_error = None;
            changed = true;
        } else {
            // custom: start from what was picked
            if let Dates::Range(a, b) = f.dates {
                f.since_text = a.map(day_text).unwrap_or_default();
                f.until_text = b.map(day_text).unwrap_or_default();
            }
            f.dates = Dates::Range(None, None);
        }
    }
    if matches!(f.dates, Dates::Range(..)) {
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Since").color(pl.subtext));
            go |= ui
                .add(
                    egui::TextEdit::singleline(&mut f.since_text)
                        .hint_text("YYYY-MM-DD")
                        .desired_width(84.0),
                )
                .lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.label(RichText::new("until").color(pl.subtext));
            go |= ui
                .add(
                    egui::TextEdit::singleline(&mut f.until_text)
                        .hint_text("YYYY-MM-DD")
                        .desired_width(84.0),
                )
                .lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            go |= ui.button("Apply").clicked();
        });
        if go {
            let parse = |s: &str, end: bool| -> Result<Option<i64>, String> {
                if s.trim().is_empty() {
                    Ok(None)
                } else {
                    parse_day(s, end)
                        .map(Some)
                        .ok_or_else(|| format!("“{}” isn't a date like 2026-01-31", s.trim()))
                }
            };
            match (parse(&f.since_text, false), parse(&f.until_text, true)) {
                (Ok(a), Ok(b)) if a.zip(b).is_some_and(|(a, b)| a > b) => {
                    f.date_error = Some("“Since” is after “until”".into());
                }
                (Ok(a), Ok(b)) => {
                    f.dates = Dates::Range(a, b);
                    f.date_error = None;
                    changed = true;
                }
                (Err(e), _) | (_, Err(e)) => f.date_error = Some(e),
            }
        }
        if let Some(e) = &f.date_error {
            ui.label(RichText::new(e).small().color(pl.red));
        }
    }

    heading(ui, "PATH");
    let mut go = false;
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut f.path_text)
                .hint_text("src/ or path/to/file")
                .desired_width(210.0),
        );
        go |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        go |= ui.button("Apply").clicked();
    });
    ui.label(
        RichText::new("Commits that changed this file or folder")
            .small()
            .color(pl.faint),
    );
    if go {
        let p = clean_path(&f.path_text);
        if p != f.path {
            f.path = p;
            changed = true;
        }
    }

    if f.active() {
        ui.separator();
        if ui.button("Clear all filters").clicked() {
            f.clear();
            changed = true;
            ui.close();
        }
    }
    changed
}

/// One pill: `text` with a ✕; returns true when the ✕ (or the pill) is clicked.
fn pill(ui: &mut egui::Ui, text: &str, color: Color32, tip: &str) -> bool {
    let font = FontId::proportional(12.0);
    let g = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let size = vec2(g.size().x + 30.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        11.0,
        theme::alpha(color, if hovered { 0.24 } else { 0.14 }),
    );
    painter.rect_stroke(
        rect,
        11.0,
        Stroke::new(1.0, theme::alpha(color, 0.45)),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    // ✕ drawn with lines
    let x = pos2(rect.right() - 11.0, rect.center().y);
    let s = 3.2;
    let xc = if hovered { pal(ui).text_strong } else { color };
    painter.line_segment([x + vec2(-s, -s), x + vec2(s, s)], Stroke::new(1.4, xc));
    painter.line_segment([x + vec2(-s, s), x + vec2(s, -s)], Stroke::new(1.4, xc));
    let resp = if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    };
    resp.clicked()
}

/// Row of pills for what is filtered ("author: Krit ✕" …) with Clear filters; nothing when the
/// whole history is shown.
pub fn pills(ui: &mut egui::Ui, tab: &mut RepoTab) {
    let f = &tab.hist;
    let p = &f.prefs;
    if !f.active() && p.pinned.is_none() {
        return;
    }
    let pl = pal(ui);
    enum Clear {
        Scope,
        Solo,
        Hidden,
        Pin,
        FirstParent,
        Author,
        Dates,
        Path,
        All,
    }
    let mut items: Vec<(String, Color32, String, Clear)> = Vec::new();
    if let Some(s) = &p.solo {
        items.push((
            format!("solo: {}", short_ref(s)),
            pl.accent_hover,
            "Only this branch and its upstream".into(),
            Clear::Solo,
        ));
    } else if p.current_only {
        items.push((
            "current branch only".into(),
            pl.accent_hover,
            "Only the checked-out branch and its upstream".into(),
            Clear::Scope,
        ));
    }
    if !p.hidden.is_empty() && p.solo.is_none() && !p.current_only {
        let names: Vec<&str> = p.hidden.iter().map(|s| short_ref(s)).collect();
        let text = if names.len() == 1 {
            format!("hidden: {}", names[0])
        } else {
            format!("{} hidden", names.len())
        };
        items.push((
            text,
            pl.subtext,
            format!("Hidden in the graph:\n{}", names.join("\n")),
            Clear::Hidden,
        ));
    }
    if p.first_parent {
        items.push((
            "first-parent".into(),
            pl.teal,
            "Only the first parent of merges".into(),
            Clear::FirstParent,
        ));
    }
    if let Some(a) = &f.author {
        items.push((
            format!("author: {a}"),
            pl.purple,
            String::new(),
            Clear::Author,
        ));
    }
    match f.dates {
        Dates::Any => {}
        Dates::Days(n) => {
            let t = match n {
                7 => "last 7 days".to_string(),
                30 => "last 30 days".to_string(),
                365 => "last year".to_string(),
                n => format!("last {n} days"),
            };
            items.push((t, pl.yellow, String::new(), Clear::Dates));
        }
        Dates::Range(a, b) => {
            let t = match (a, b) {
                (Some(a), Some(b)) => format!("{} – {}", day_text(a), day_text(b)),
                (Some(a), None) => format!("since {}", day_text(a)),
                (None, Some(b)) => format!("until {}", day_text(b)),
                (None, None) => String::new(),
            };
            if !t.is_empty() {
                items.push((t, pl.yellow, String::new(), Clear::Dates));
            }
        }
    }
    if let Some(path) = &f.path {
        items.push((
            format!("path: {path}"),
            pl.green,
            "Commits that changed this file or folder".into(),
            Clear::Path,
        ));
    }
    if let Some(pin) = &p.pinned {
        items.push((
            format!("pinned: {}", short_ref(pin)),
            pl.orange,
            "This branch's main line takes the first lane".into(),
            Clear::Pin,
        ));
    }
    if items.is_empty() {
        return;
    }
    let mut clear = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        ui.label(RichText::new("Showing").color(pl.faint));
        for (text, color, tip, c) in items {
            if pill(ui, &text, color, &tip) {
                clear = Some(c);
            }
        }
        if f.active() {
            if ui
                .add(
                    egui::Button::new(RichText::new("Clear filters").color(pl.accent_hover))
                        .frame(false),
                )
                .clicked()
            {
                clear = Some(Clear::All);
            }
            if !tab.is_loading() && tab.commits.is_empty() {
                ui.label(RichText::new("No commits match").color(pl.orange));
            }
        }
    });
    ui.add_space(2.0);
    let Some(c) = clear else { return };
    let f = &mut tab.hist;
    match c {
        Clear::Scope => f.prefs.current_only = false,
        Clear::Solo => f.prefs.solo = None,
        Clear::Hidden => f.prefs.hidden.clear(),
        Clear::Pin => f.prefs.pinned = None,
        Clear::FirstParent => f.prefs.first_parent = false,
        Clear::Author => f.author = None,
        Clear::Dates => {
            f.dates = Dates::Any;
            f.date_error = None;
        }
        Clear::Path => {
            f.path = None;
            f.path_text.clear();
        }
        Clear::All => f.clear(),
    }
    reload(tab, ui.ctx());
}

/// Dev only (`FOXGIT_DEMO=graphfilter[:solo|pin|hidden|popup]`): put filters on the active tab.
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, arg: &str, ctx: &egui::Context) {
    let first_other = tab
        .refs
        .locals
        .iter()
        .find(|b| !b.is_head)
        .map(|b| format!("refs/heads/{}", b.name));
    let head = head_ref(tab);
    let p = &mut tab.hist.prefs;
    match arg {
        "solo" => p.solo = first_other,
        // develop (or the current branch) to the left, the newer main commits move right
        "pin" => p.pinned = first_other.or(head),
        "hidden" => {
            let names: Vec<String> = tab
                .refs
                .locals
                .iter()
                .filter(|b| !b.is_head)
                .take(2)
                .map(|b| format!("refs/heads/{}", b.name))
                .collect();
            tab.hist.prefs.hidden.extend(names);
            if let Some(t) = tab.refs.tags.first() {
                tab.hist.prefs.hidden.insert(format!("refs/tags/{}", t.0));
            }
        }
        "popup" => tab.hist.demo_popup = true,
        _ => {
            let head = tab
                .repo
                .repo
                .head()
                .ok()
                .and_then(|h| h.peel_to_commit().ok());
            tab.hist.author = head.and_then(|c| c.author().name().ok().map(String::from));
            tab.hist.dates = Dates::Days(365);
            tab.hist.path = Some("src".into());
            tab.hist.prefs.first_parent = true;
        }
    }
    tab.start_history_load(Some(ctx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = crate::git::run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
    }

    fn commit(d: &Path, file: &str, text: &str, msg: &str, extra: &[&str]) {
        if let Some(parent) = Path::new(file).parent() {
            fs::create_dir_all(d.join(parent)).unwrap();
        }
        fs::write(d.join(file), text).unwrap();
        git(d, &["add", "."]);
        let mut args = vec!["commit", "-q", "-m", msg];
        args.extend_from_slice(extra);
        git(d, &args);
    }

    /// main: m1 - m2 - merge(feature f1) - m3 ; feature f1 merged; topic t1 (unmerged); tag v1 on t1.
    fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Ann"]);
        git(d, &["config", "user.email", "ann@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        commit(d, "README", "hi\n", "m1", &["--date=2020-01-01T10:00:00"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        commit(
            d,
            "src/f.txt",
            "f\n",
            "f1",
            &[
                "--date=2020-02-01T10:00:00",
                "--author=Bob <bob@example.com>",
            ],
        );
        git(d, &["checkout", "-q", "main"]);
        commit(
            d,
            "README",
            "hi there\n",
            "m2",
            &["--date=2020-03-01T10:00:00"],
        );
        git(d, &["merge", "-q", "--no-ff", "--no-commit", "feature"]);
        git(
            d,
            &[
                "commit",
                "-q",
                "-m",
                "merge feature",
                "--date=2020-04-01T10:00:00",
            ],
        );
        commit(d, "src/g.txt", "g\n", "m3", &["--date=2021-01-01T10:00:00"]);
        git(d, &["checkout", "-q", "-b", "topic", "HEAD~1"]);
        commit(
            d,
            "docs/t.txt",
            "t\n",
            "t1",
            &[
                "--date=2021-06-01T10:00:00",
                "--author=Bob <bob@example.com>",
            ],
        );
        git(d, &["tag", "v1"]);
        git(d, &["checkout", "-q", "main"]);
        t
    }

    fn subjects(repo: &Repo, q: &Query) -> Vec<String> {
        let (c, rows) = load(repo, q, 100).unwrap();
        assert_eq!(c.len(), rows.len());
        c.iter().map(|c| c.summary.clone()).collect()
    }

    fn has(v: &[String], s: &str) -> bool {
        v.iter().any(|x| x == s)
    }

    #[test]
    fn plain_query_matches_the_full_history() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        let all = subjects(&repo, &Query::default());
        assert_eq!(all.len(), 6, "{all:?}");
        let plain: Vec<String> = repo
            .commits(100)
            .unwrap()
            .iter()
            .map(|c| c.summary.clone())
            .collect();
        assert_eq!(all, plain);
    }

    #[test]
    fn hidden_branches_and_tags_leave_the_graph() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        // the topic commit is reachable from both the branch and the tag
        let q = Query {
            hidden: vec!["refs/heads/topic".into()],
            ..Default::default()
        };
        assert!(has(&subjects(&repo, &q), "t1"), "the tag still shows it");
        let q = Query {
            hidden: vec!["refs/heads/topic".into(), "refs/tags/v1".into()],
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert!(!has(&v, "t1"), "{v:?}");
        assert_eq!(v.len(), 5);
        // the checked-out branch can't be hidden
        let q = Query {
            hidden: vec![
                "refs/heads/main".into(),
                "refs/heads/topic".into(),
                "refs/tags/v1".into(),
            ],
            ..Default::default()
        };
        assert!(has(&subjects(&repo, &q), "m3"));
    }

    #[test]
    fn solo_and_current_branch_scope() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        let q = Query {
            solo: Some("refs/heads/topic".into()),
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert!(has(&v, "t1") && !has(&v, "m3"), "{v:?}");
        let q = Query {
            current_only: true,
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert!(has(&v, "m3") && !has(&v, "t1"), "{v:?}");
        // a soloed branch that is gone shows everything instead of nothing
        let q = Query {
            solo: Some("refs/heads/gone".into()),
            ..Default::default()
        };
        assert_eq!(subjects(&repo, &q).len(), 6);
    }

    #[test]
    fn first_parent_follows_the_main_line() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        let q = Query {
            current_only: true,
            first_parent: true,
            ..Default::default()
        };
        let (c, rows) = load(&repo, &q, 100).unwrap();
        let v: Vec<&str> = c.iter().map(|c| c.summary.as_str()).collect();
        assert!(!v.contains(&"f1"), "{v:?}");
        assert_eq!(v.len(), 4); // m3, merge, m2, m1
        assert!(rows.iter().all(|r| r.width == 1), "one straight lane");
        // the merge still knows both its parents (shown in the details)
        assert!(c.iter().any(|c| c.parents.len() == 2));
    }

    #[test]
    fn author_filter_keeps_the_graph_connected() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        let q = Query {
            author: Some("BOB@example.com".into()),
            ..Default::default()
        };
        let (c, rows) = load(&repo, &q, 100).unwrap();
        let v: Vec<&str> = c.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(v, ["t1", "f1"]);
        // t1's parent (m3? no: merge) is Ann's; its line is rewritten to f1, the nearest Bob commit
        assert!(
            rows[0].segments.iter().any(|s| s.to_lane == rows[1].lane),
            "{:?}",
            rows[0]
        );
        assert_eq!(
            rows.iter().map(|r| r.width).max(),
            Some(1),
            "no dangling lanes"
        );
    }

    #[test]
    fn date_and_path_filters() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        let q = Query {
            since: parse_day("2021-01-01", false),
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert_eq!(v.len(), 2, "{v:?}"); // m3, t1
        let q = Query {
            until: parse_day("2020-02-01", true),
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert!(has(&v, "m1") && has(&v, "f1") && v.len() == 2, "{v:?}");
        // a folder: f1 and m3 changed src/; the merge brought f.txt but equals its second parent
        let q = Query {
            path: clean_path("./src/"),
            ..Default::default()
        };
        let v = subjects(&repo, &q);
        assert_eq!(v, ["m3", "f1"]);
        let q = Query {
            path: Some("src/f.txt".into()),
            ..Default::default()
        };
        assert_eq!(subjects(&repo, &q), ["f1"]);
    }

    #[test]
    fn pinned_branch_takes_lane_zero() {
        let t = setup();
        let repo = Repo::open(t.path()).unwrap();
        // topic's tip is the newest commit: unpinned it takes lane 0
        let (c, rows) = load(&repo, &Query::default(), 100).unwrap();
        assert_eq!(c[0].summary, "t1");
        assert_eq!(rows[0].lane, 0);
        let q = Query {
            pinned: Some("refs/heads/main".into()),
            ..Default::default()
        };
        let (c, rows) = load(&repo, &q, 100).unwrap();
        for (c, r) in c.iter().zip(&rows) {
            let main_line =
                ["m3", "m2", "m1"].contains(&c.summary.as_str()) || c.parents.len() == 2;
            assert_eq!(r.lane == 0, main_line, "{} in lane {}", c.summary, r.lane);
        }
        // also through the filtered walk
        let q = Query {
            pinned: Some("refs/heads/main".into()),
            first_parent: true,
            ..Default::default()
        };
        let (c, rows) = load(&repo, &q, 100).unwrap();
        let t1 = c.iter().position(|c| c.summary == "t1").unwrap();
        assert_ne!(rows[t1].lane, 0);
    }

    #[test]
    fn prefs_persist_and_load() {
        let p = Prefs {
            hidden: ["refs/heads/x".to_string()].into(),
            pinned: Some("refs/heads/main".into()),
            ..Default::default()
        };
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Prefs>(&json).unwrap(), p);
        // older / partial state still loads
        assert_eq!(
            serde_json::from_str::<Prefs>("{}").unwrap(),
            Prefs::default()
        );
        let dir = PathBuf::from("/tmp/foxgit-histfilter-test-repo");
        remember(&dir, &p);
        assert_eq!(Filter::for_repo(&dir).prefs, p);
        assert!(saved().iter().any(|(d, x)| *d == dir && *x == p));
        remember(&dir, &Prefs::default());
        assert!(
            !saved().iter().any(|(d, _)| *d == dir),
            "nothing set: not saved"
        );
    }

    /// `RT_BENCH=/path/to/big/repo cargo test --release bench_filtered_load -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_filtered_load() {
        let path = std::env::var("RT_BENCH").expect("set RT_BENCH");
        let repo = Repo::open(Path::new(&path)).unwrap();
        let first = repo.commits(1).unwrap();
        let author = first.first().map(|c| c.author.clone());
        let head = repo
            .repo
            .head()
            .ok()
            .and_then(|h| h.name().ok().map(String::from));
        let cases = [
            ("plain", Query::default()),
            (
                "pinned HEAD",
                Query {
                    pinned: head.clone(),
                    ..Default::default()
                },
            ),
            (
                "current only",
                Query {
                    current_only: true,
                    ..Default::default()
                },
            ),
            (
                "first-parent",
                Query {
                    first_parent: true,
                    ..Default::default()
                },
            ),
            (
                "author",
                Query {
                    author,
                    ..Default::default()
                },
            ),
            (
                "path README.md",
                Query {
                    path: Some("README.md".into()),
                    ..Default::default()
                },
            ),
        ];
        for (name, q) in cases {
            let t = std::time::Instant::now();
            let (c, rows) = load(&repo, &q, 100_000).unwrap();
            println!(
                "{name:>14}: {} commits, max {} lanes, {:?}",
                c.len(),
                rows.iter().map(|r| r.width).max().unwrap_or(0),
                t.elapsed()
            );
        }
    }

    #[test]
    fn filter_helpers() {
        assert_eq!(clean_path(" ./src/ui/ "), Some("src/ui".into()));
        assert_eq!(clean_path("/"), None);
        assert_eq!(clean_path("."), None);
        assert!(parse_day("2026-13-01", false).is_none());
        let a = parse_day("2026-01-31", false).unwrap();
        let b = parse_day("2026-01-31", true).unwrap();
        assert_eq!(b - a, 86_399);
        assert_eq!(day_text(a), "2026-01-31");
        let mut f = Filter {
            author: Some("x".into()),
            dates: Dates::Days(7),
            ..Default::default()
        };
        f.prefs.pinned = Some("refs/heads/main".into());
        f.prefs.first_parent = true;
        assert_eq!(f.commit_filters(), 2);
        assert!(f.active());
        let q = f.query();
        assert!(q.since.is_some() && q.picks_commits() && !q.picks_tips());
        f.clear();
        assert!(!f.active());
        assert_eq!(
            f.prefs.pinned.as_deref(),
            Some("refs/heads/main"),
            "the pin stays"
        );
        assert_eq!(short_ref("refs/remotes/origin/a/b"), "origin/a/b");
    }
}
