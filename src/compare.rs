//! Compare two commits / branches / tags (History commit menu "Compare with…", ⌘/Ctrl-click two
//! commits → "Compare these two", branch and tag menus, palette "Compare…"): a window with A and
//! B pickers and two tabs — **Files**: what B changed since it split from A (tree of the
//! merge-base → tree of B, three-dot) or every difference between A and B (two-dot) — and
//! **Commits**: only in B / only in A. Everything is read with libgit2 on a thread.
//!
//! Also owns the app's Compare / Browse windows (`Windows`) and the menu items the views add.

use crate::app::{Action, RepoTab};
use crate::git::{ChangeKind, CommitInfo, DiffTarget, FileChange, FileDiff, Repo};
use crate::restore::{Out, Req};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};
use git2::{Oid, Repository};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Files listed (with +/− counts) at most.
pub const MAX_FILES: usize = 5000;
/// Commits listed per side at most.
pub const MAX_COMMITS: usize = 2000;
/// Commits offered in the pickers (newest first).
const PICK_COMMITS: usize = 400;
const FILE_ROW: f32 = 24.0;
const COMMIT_ROW: f32 = 40.0;

// ---------------------------------------------------------------------------
// Background work
// ---------------------------------------------------------------------------

/// Work done on a thread with its own `Repository`.
pub enum Job<T> {
    Loading(Receiver<Result<T, String>>),
    Ready(Result<T, String>),
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(
        repo: &Path,
        ctx: &egui::Context,
        f: impl FnOnce(&Repository) -> Result<T, String> + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let (repo, ctx) = (repo.to_path_buf(), ctx.clone());
        std::thread::spawn(move || {
            let r = Repository::open(&repo)
                .map_err(|e| e.message().to_string())
                .and_then(|r| f(&r));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        Job::Loading(rx)
    }

    pub fn poll(&mut self) {
        if let Job::Loading(rx) = self {
            match rx.try_recv() {
                Ok(r) => *self = Job::Ready(r),
                Err(TryRecvError::Disconnected) => {
                    *self = Job::Ready(Err("The background job stopped".into()))
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub fn ready(&self) -> Option<&Result<T, String>> {
        match self {
            Job::Ready(r) => Some(r),
            Job::Loading(_) => None,
        }
    }
}

// ---------------------------------------------------------------------------
// libgit2 parts (pure, unit-tested)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// merge-base(A, B) → B: what B changed since they split (`A...B`, like a pull request).
    SinceSplit,
    /// A → B: every difference between the two (`A..B`).
    Direct,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStat {
    pub path: String,
    /// Old path of a renamed file.
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

#[derive(Clone, Debug)]
pub struct CommitRow {
    pub oid: Oid,
    pub summary: String,
    pub author: String,
    pub when: i64,
}

pub struct Summary {
    pub a: Oid,
    pub b: Oid,
    /// Where they split (None = no common history).
    pub base: Option<Oid>,
    /// Newest first, at most `MAX_COMMITS`; the counts are exact.
    pub only_a: Vec<CommitRow>,
    pub only_b: Vec<CommitRow>,
    pub n_only_a: usize,
    pub n_only_b: usize,
}

impl Summary {
    /// The commit whose files are the "before" side.
    pub fn old_side(&self, mode: Mode) -> Oid {
        match mode {
            Mode::Direct => self.a,
            Mode::SinceSplit => self.base.unwrap_or(self.a),
        }
    }
}

pub struct Files {
    /// At most `MAX_FILES`.
    pub list: Vec<FileStat>,
    /// Files changed in all.
    pub total: usize,
    pub added: usize,
    pub removed: usize,
}

fn msg(e: git2::Error) -> String {
    e.message().to_string()
}

fn short(oid: Oid) -> String {
    oid.to_string()[..7].to_string()
}

/// A branch, tag, SHA or revision expression → commit.
pub fn resolve(repo: &Repository, spec: &str) -> Result<Oid, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("Pick a branch, tag or commit".into());
    }
    repo.revparse_single(spec)
        .and_then(|o| o.peel_to_commit())
        .map(|c| c.id())
        .map_err(|_| format!("“{spec}” isn't a branch, tag or commit in this repository"))
}

/// Commits reachable from `include` but not from `exclude`, newest first, at most `cap`.
pub fn only_in(
    repo: &Repository,
    include: Oid,
    exclude: Oid,
    cap: usize,
) -> Result<Vec<CommitRow>, String> {
    let mut walk = repo.revwalk().map_err(msg)?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(msg)?;
    walk.push(include).map_err(msg)?;
    walk.hide(exclude).map_err(msg)?;
    let mut out = Vec::new();
    for oid in walk.flatten().take(cap) {
        let Ok(c) = repo.find_commit(oid) else {
            continue;
        };
        out.push(CommitRow {
            oid,
            summary: c.summary().ok().flatten().unwrap_or("").to_string(),
            author: c.author().name().unwrap_or("").to_string(),
            when: c.time().seconds(),
        });
    }
    Ok(out)
}

pub fn summary(repo: &Repository, a: Oid, b: Oid) -> Result<Summary, String> {
    let base = repo.merge_base(a, b).ok();
    let (n_only_b, n_only_a) = if a == b {
        (0, 0)
    } else {
        repo.graph_ahead_behind(b, a).map_err(msg)?
    };
    let side = |inc: Oid, exc: Oid, n: usize| {
        if n == 0 {
            Ok(Vec::new())
        } else {
            only_in(repo, inc, exc, MAX_COMMITS)
        }
    };
    Ok(Summary {
        a,
        b,
        base,
        only_b: side(b, a, n_only_b)?,
        only_a: side(a, b, n_only_a)?,
        n_only_a,
        n_only_b,
    })
}

fn delta_kind(s: git2::Delta) -> ChangeKind {
    match s {
        git2::Delta::Added | git2::Delta::Copied => ChangeKind::Added,
        git2::Delta::Deleted => ChangeKind::Deleted,
        git2::Delta::Renamed => ChangeKind::Renamed,
        git2::Delta::Typechange => ChangeKind::TypeChange,
        _ => ChangeKind::Modified,
    }
}

fn file_path(f: git2::DiffFile) -> String {
    f.path()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn tree_of(repo: &Repository, commit: Oid) -> Result<git2::Tree<'_>, String> {
    repo.find_commit(commit).and_then(|c| c.tree()).map_err(msg)
}

/// Files that differ between the trees of commits `old` and `new` (renames found), with line
/// counts; at most `cap` listed.
pub fn files(repo: &Repository, old: Oid, new: Oid, cap: usize) -> Result<Files, String> {
    let (ot, nt) = (tree_of(repo, old)?, tree_of(repo, new)?);
    let mut diff = repo
        .diff_tree_to_tree(Some(&ot), Some(&nt), None)
        .map_err(msg)?;
    let mut find = git2::DiffFindOptions::new();
    find.renames(true);
    diff.find_similar(Some(&mut find)).map_err(msg)?;
    let total = diff.deltas().len();
    let mut out = Files {
        list: Vec::with_capacity(total.min(cap)),
        total,
        added: 0,
        removed: 0,
    };
    for (i, d) in diff.deltas().enumerate().take(cap) {
        let kind = delta_kind(d.status());
        let path = if kind == ChangeKind::Deleted {
            file_path(d.old_file())
        } else {
            file_path(d.new_file())
        };
        let old_path = (kind == ChangeKind::Renamed).then(|| file_path(d.old_file()));
        let (added, removed, binary) = match git2::Patch::from_diff(&diff, i) {
            Ok(Some(p)) => {
                let binary = p.delta().flags().is_binary();
                let (_, a, r) = p.line_stats().unwrap_or((0, 0, 0));
                (a, r, binary)
            }
            _ => (0, 0, true),
        };
        out.added += added;
        out.removed += removed;
        out.list.push(FileStat {
            path,
            old_path,
            kind,
            added,
            removed,
            binary,
        });
    }
    Ok(out)
}

/// The diff of one file between the trees of `old` and `new`.
pub fn file_diff(
    repo: &Repository,
    old: Oid,
    new: Oid,
    f: &FileStat,
    context: u32,
) -> Result<FileDiff, String> {
    let (ot, nt) = (tree_of(repo, old)?, tree_of(repo, new)?);
    let mut opts = git2::DiffOptions::new();
    opts.context_lines(context)
        .disable_pathspec_match(true)
        .pathspec(&f.path);
    if let Some(o) = &f.old_path {
        opts.pathspec(o);
    }
    let mut diff = repo
        .diff_tree_to_tree(Some(&ot), Some(&nt), Some(&mut opts))
        .map_err(msg)?;
    if f.old_path.is_some() {
        let mut find = git2::DiffFindOptions::new();
        find.renames(true);
        diff.find_similar(Some(&mut find)).map_err(msg)?;
    }
    Repo::to_file_diff(&diff)
}

/// Older first: the commit further down the loaded history is A.
pub fn pair_order(commits: &[CommitInfo], x: Oid, y: Oid) -> (Oid, Oid) {
    let pos = |o: Oid| commits.iter().position(|c| c.oid == o).unwrap_or(0);
    if pos(x) >= pos(y) {
        (x, y)
    } else {
        (y, x)
    }
}

// ---------------------------------------------------------------------------
// Pickers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandKind {
    Head,
    Local,
    Remote,
    Tag,
    Commit,
}

/// Something to compare: a branch, tag or commit.
#[derive(Clone, Debug)]
pub struct Cand {
    pub label: String,
    pub detail: String,
    /// What `resolve` gets.
    pub spec: String,
    pub kind: CandKind,
}

/// Current branch, branches, remote branches, tags, then recent commits.
pub fn candidates(tab: &RepoTab) -> Vec<Cand> {
    let mut v = Vec::new();
    let cand = |label: &str, detail: &str, kind| Cand {
        label: label.to_string(),
        detail: detail.to_string(),
        spec: label.to_string(),
        kind,
    };
    for b in &tab.refs.locals {
        if b.is_head {
            v.insert(0, cand(&b.name, "current branch", CandKind::Head));
        } else {
            v.push(cand(&b.name, "", CandKind::Local));
        }
    }
    for r in &tab.refs.remotes {
        v.push(cand(&r.name, "", CandKind::Remote));
    }
    for (t, _) in &tab.refs.tags {
        v.push(cand(t, "tag", CandKind::Tag));
    }
    for c in tab.commits.iter().take(PICK_COMMITS) {
        v.push(Cand {
            label: c.short.clone(),
            detail: c.summary.clone(),
            spec: c.oid.to_string(),
            kind: CandKind::Commit,
        });
    }
    v
}

/// Indices of the candidates matching `q` (fuzzy), best first; refs before commits when `q`
/// is empty.
pub fn matches(cands: &[Cand], q: &str, limit: usize) -> Vec<usize> {
    let mut hits: Vec<(i32, usize)> = cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            crate::palette::score(q, &format!("{} {}", c.label, c.detail)).map(|s| (s, i))
        })
        .collect();
    if !q.trim().is_empty() {
        // an exact name first, then the best fuzzy score (stable: refs before commits)
        hits.sort_by_key(|&(s, i)| (cands[i].label != q.trim(), std::cmp::Reverse(s)));
    }
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

/// The branch to compare a branch with by default: main / master / trunk / develop, else the
/// remote's default branch.
pub fn default_base(tab: &RepoTab) -> Option<String> {
    for name in ["main", "master", "trunk", "develop"] {
        if tab.refs.locals.iter().any(|b| b.name == name) {
            return Some(name.to_string());
        }
    }
    tab.refs
        .remote_names
        .iter()
        .filter_map(|r| {
            let head = tab
                .repo
                .repo
                .find_reference(&format!("refs/remotes/{r}/HEAD"))
                .ok()?;
            let t = head.symbolic_target().ok().flatten()?.to_string();
            Some(t.trim_start_matches("refs/remotes/").to_string())
        })
        .next()
}

fn kind_icon(p: &theme::Palette, k: CandKind) -> (&'static str, Color32) {
    match k {
        CandKind::Head => ("●", p.green),
        CandKind::Local => (theme::BRANCH, p.subtext),
        CandKind::Remote => ("☁", p.blue),
        CandKind::Tag => ("🏷", p.yellow),
        CandKind::Commit => ("•", p.faint),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    A,
    B,
}

/// The A or B button + its search popup. Returns the spec picked this frame.
#[allow(clippy::too_many_arguments)]
fn picker(
    ui: &mut egui::Ui,
    side: Side,
    shown: &str,
    cands: &[Cand],
    query: &mut String,
    open_now: bool,
    repo: Option<&Repository>,
    width: f32,
) -> Option<String> {
    let p = theme::pal(ui);
    let (tag, tag_color, tip) = match side {
        Side::A => ("A", p.red, "A — the base: what B is compared against"),
        Side::B => ("B", p.green, "B — the side whose changes you see"),
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let resp = resp.on_hover_text(tip);
    let popup_id = egui::Popup::default_response_id(&resp);
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if open_now && !was_open {
        egui::Popup::open_id(ui.ctx(), popup_id);
    }
    let just_opened = !was_open && (open_now || resp.clicked());
    let painter = ui.painter_at(rect);
    let fill = if resp.hovered() || was_open {
        p.surface1
    } else {
        p.surface0
    };
    painter.rect_filled(rect, 7.0, fill);
    painter.rect_stroke(
        rect,
        7.0,
        Stroke::new(1.0, if was_open { p.accent } else { p.border }),
        egui::StrokeKind::Inside,
    );
    let pill = Rect::from_min_size(rect.left_top() + vec2(6.0, 6.0), vec2(18.0, 18.0));
    painter.rect_filled(pill, 5.0, theme::alpha(tag_color, 0.20));
    painter.text(
        pill.center(),
        egui::Align2::CENTER_CENTER,
        tag,
        FontId::proportional(11.5),
        tag_color,
    );
    let (text, color) = if shown.is_empty() {
        ("Pick a branch, tag or commit…", p.faint)
    } else {
        (shown, p.text_strong)
    };
    let text_rect = Rect::from_min_max(
        pos2(pill.right() + 8.0, rect.top()),
        pos2(rect.right() - 22.0, rect.bottom()),
    );
    ui.painter_at(text_rect).text(
        pos2(text_rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        color,
    );
    theme::paint_caret(
        &painter,
        pos2(rect.right() - 12.0, rect.center().y),
        true,
        p.subtext,
    );

    let mut picked: Option<String> = None;
    egui::Popup::menu(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width.max(380.0))
        .show(|ui| {
            ui.set_min_width(width.max(380.0));
            let te = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text("Branch, tag, SHA or HEAD~2…")
                    .desired_width(f32::INFINITY),
            );
            // typing goes to the search box while the list is open
            if just_opened || ui.memory(|m| m.focused().is_none()) {
                te.request_focus();
            }
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let typed = query.trim().to_string();
            let hits = matches(cands, &typed, 200);
            let exact = hits.first().is_some_and(|&i| cands[i].label == typed);
            let typed_oid = (!typed.is_empty() && !exact)
                .then(|| repo.and_then(|r| resolve(r, &typed).ok()))
                .flatten();
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(340.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(oid) = typed_oid {
                        if ui
                            .button(format!("Use “{typed}”  →  {}", short(oid)))
                            .clicked()
                        {
                            picked = Some(typed.clone());
                        }
                    }
                    for &i in &hits {
                        let c = &cands[i];
                        let (icon, ic) = kind_icon(p, c.kind);
                        let mut job = egui::text::LayoutJob::default();
                        let f = FontId::proportional(13.0);
                        job.append(icon, 0.0, egui::TextFormat::simple(f.clone(), ic));
                        let font = if c.kind == CandKind::Commit {
                            FontId::monospace(12.0)
                        } else {
                            f.clone()
                        };
                        job.append(&c.label, 8.0, egui::TextFormat::simple(font, p.text));
                        if !c.detail.is_empty() {
                            job.append(&c.detail, 10.0, egui::TextFormat::simple(f, p.faint));
                        }
                        let sel = c.spec == shown || c.label == shown;
                        if ui
                            .add(egui::Button::selectable(sel, job).truncate())
                            .clicked()
                        {
                            picked = Some(c.spec.clone());
                        }
                    }
                    if hits.is_empty() && typed_oid.is_none() {
                        ui.label(RichText::new("No branch, tag or commit matches").color(p.faint));
                    }
                });
            if enter && picked.is_none() {
                picked = typed_oid
                    .map(|_| typed.clone())
                    .or_else(|| hits.first().map(|&i| cands[i].spec.clone()));
            }
            if picked.is_some() {
                ui.close();
            }
        });
    if picked.is_some() {
        query.clear();
    }
    picked
}

// ---------------------------------------------------------------------------
// Compare window
// ---------------------------------------------------------------------------

type FilesKey = (Oid, Oid);

pub struct Compare {
    pub repo: PathBuf,
    name: String,
    git: Result<Repo, String>,
    cands: Vec<Cand>,
    pub a: String,
    pub b: String,
    mode: Mode,
    commits_tab: bool,
    summary: Option<((String, String), Job<Summary>)>,
    files: Vec<(FilesKey, Job<Files>)>,
    filter: String,
    file: Option<FileStat>,
    file_diff: Option<((FilesKey, String), Result<FileDiff, String>)>,
    commit: Option<Oid>,
    commit_files: Vec<FileChange>,
    commit_file: Option<String>,
    commit_diff: Option<((Oid, String), Result<FileDiff, String>)>,
    /// Open this side's picker on the next frame ("Compare with…").
    pick_next: Option<Side>,
    queries: [String; 2],
    open: bool,
}

impl Compare {
    pub fn new(tab: &RepoTab, a: Option<String>, b: Option<String>) -> Self {
        let mut c = Self {
            repo: tab.path.clone(),
            name: tab.name.clone(),
            git: Repo::open(&tab.path),
            cands: Vec::new(),
            a: String::new(),
            b: String::new(),
            mode: Mode::SinceSplit,
            commits_tab: false,
            summary: None,
            files: Vec::new(),
            filter: String::new(),
            file: None,
            file_diff: None,
            commit: None,
            commit_files: Vec::new(),
            commit_file: None,
            commit_diff: None,
            pick_next: None,
            queries: Default::default(),
            open: true,
        };
        c.set(tab, a, b);
        c
    }

    /// New A / B (from a menu); refreshes the picker lists.
    pub fn set(&mut self, tab: &RepoTab, a: Option<String>, b: Option<String>) {
        self.cands = candidates(tab);
        self.pick_next = match (&a, &b) {
            (None, _) => Some(Side::A),
            (_, None) => Some(Side::B),
            _ => None,
        };
        self.a = a.unwrap_or_default();
        self.b = b.unwrap_or_default();
        self.open = true;
        self.reset();
    }

    pub fn show_commits(&mut self, on: bool) {
        self.commits_tab = on;
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    fn reset(&mut self) {
        self.summary = None;
        self.files.clear();
        self.file = None;
        self.file_diff = None;
        self.commit = None;
        self.commit_files.clear();
        self.commit_file = None;
        self.commit_diff = None;
    }

    /// How a spec shows on its button: a commit as `abc1234 subject`.
    fn shown(&self, spec: &str) -> String {
        if let Some(c) = self.cands.iter().find(|c| c.spec == spec) {
            if c.kind == CandKind::Commit {
                return format!("{}  {}", c.label, c.detail);
            }
            return c.label.clone();
        }
        if spec.len() == 40 && spec.chars().all(|c| c.is_ascii_hexdigit()) {
            return spec[..7].to_string();
        }
        spec.to_string()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let key = (self.a.trim().to_string(), self.b.trim().to_string());
        if key.0.is_empty() || key.1.is_empty() {
            return;
        }
        if self.summary.as_ref().is_none_or(|(k, _)| *k != key) {
            self.reset();
            let (a, b) = key.clone();
            let job = Job::spawn(&self.repo, ctx, move |r| {
                let (a, b) = (resolve(r, &a)?, resolve(r, &b)?);
                summary(r, a, b)
            });
            self.summary = Some((key, job));
        }
        let Some((_, job)) = &mut self.summary else {
            return;
        };
        job.poll();
        let Some(Ok(s)) = job.ready() else {
            return;
        };
        let fk = (s.old_side(self.mode), s.b);
        if !self.files.iter().any(|(k, _)| *k == fk) {
            let job = Job::spawn(&self.repo, ctx, move |r| files(r, fk.0, fk.1, MAX_FILES));
            self.files.push((fk, job));
        }
        for (_, j) in &mut self.files {
            j.poll();
        }
    }

    fn current_files(&self) -> Option<(FilesKey, &Job<Files>)> {
        let (_, job) = self.summary.as_ref()?;
        let Some(Ok(s)) = job.ready() else {
            return None;
        };
        let fk = (s.old_side(self.mode), s.b);
        self.files
            .iter()
            .find(|(k, _)| *k == fk)
            .map(|(k, j)| (*k, j))
    }

    /// `false` when closed.
    pub fn ui(&mut self, ctx: &egui::Context, out: &mut Vec<Out>) -> bool {
        self.poll(ctx);
        let mut open = self.open;
        egui::Window::new(format!("Compare — {}", self.name))
            .id(egui::Id::unique(("compare", &self.repo)))
            .open(&mut open)
            .default_size([1120.0, 720.0])
            .collapsible(false)
            .show(ctx, |ui| {
                // keep its size while nothing is compared yet (the pickers' lists hang below)
                ui.set_min_size(vec2(760.0, 480.0));
                if let Err(e) = &self.git {
                    ui.label(RichText::new(e).color(theme::pal(ui).red));
                    return;
                }
                self.header(ui);
                ui.add_space(6.0);
                self.status_line(ui);
                ui.add_space(4.0);
                ui.separator();
                if self.commits_tab {
                    self.commits_ui(ui, out);
                } else {
                    self.files_ui(ui, out);
                }
            });
        self.open = open;
        open
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let pick_next = self.pick_next.take();
        let w = ((ui.available_width() - 160.0) / 2.0).clamp(200.0, 380.0);
        let (shown_a, shown_b) = (self.shown(&self.a), self.shown(&self.b));
        let mut set: Option<(Side, String)> = None;
        ui.horizontal(|ui| {
            let repo = self.git.as_ref().ok().map(|g| &g.repo);
            let [qa, qb] = &mut self.queries;
            if let Some(s) = picker(
                ui,
                Side::A,
                &shown_a,
                &self.cands,
                qa,
                pick_next == Some(Side::A),
                repo,
                w,
            ) {
                set = Some((Side::A, s));
            }
            if ui
                .add_sized([30.0, 30.0], egui::Button::new("⇄"))
                .on_hover_text("Swap A and B")
                .clicked()
            {
                std::mem::swap(&mut self.a, &mut self.b);
            }
            if let Some(s) = picker(
                ui,
                Side::B,
                &shown_b,
                &self.cands,
                qb,
                pick_next == Some(Side::B),
                repo,
                w,
            ) {
                set = Some((Side::B, s));
            }
            if ui
                .add_sized([30.0, 30.0], egui::Button::new("⟳"))
                .on_hover_text("Compare again (after new commits or a fetch)")
                .clicked()
            {
                self.summary = None;
            }
        });
        match set {
            Some((Side::A, s)) => self.a = s,
            Some((Side::B, s)) => self.b = s,
            None => {}
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let n_files = self
                .current_files()
                .and_then(|(_, j)| j.ready())
                .and_then(|r| r.as_ref().ok())
                .map(|f| f.total);
            let n_commits = self
                .summary
                .as_ref()
                .and_then(|(_, j)| j.ready())
                .and_then(|r| r.as_ref().ok())
                .map(|s| s.n_only_a + s.n_only_b);
            let label = |what: &str, n: Option<usize>| match n {
                Some(n) => format!("{what}  {n}"),
                None => what.to_string(),
            };
            let (lf, lc) = (label("Files", n_files), label("Commits", n_commits));
            // (two segmented controls in one row: each needs its own id scope)
            let mut idx = usize::from(self.commits_tab);
            if ui
                .push_id("compare_tab", |ui| theme::segmented(ui, &[&lf, &lc], &mut idx))
                .inner
            {
                self.commits_tab = idx == 1;
            }
            if !self.commits_tab {
                ui.add_space(12.0);
                let mut m = usize::from(self.mode == Mode::Direct);
                let modes = ["Since they split", "Directly"];
                if ui
                    .push_id("compare_mode", |ui| theme::segmented(ui, &modes, &mut m))
                    .inner
                {
                    self.mode = if m == 1 {
                        Mode::Direct
                    } else {
                        Mode::SinceSplit
                    };
                    self.file = None;
                    self.file_diff = None;
                }
                ui.add_space(6.0);
                let explain = match self.mode {
                    Mode::SinceSplit => {
                        "What B changed since it split from A (A...B) — like a pull request of B into A"
                    }
                    Mode::Direct => {
                        "Every difference between A's and B's files (A..B) — includes what A changed"
                    }
                };
                ui.add(egui::Label::new(RichText::new(explain).small().color(p.subtext)).truncate());
            }
        });
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        if self.a.trim().is_empty() || self.b.trim().is_empty() {
            ui.label(
                RichText::new(
                    "Pick what to compare: A is the base, B the side whose changes you see.",
                )
                .color(p.subtext),
            );
            return;
        }
        let Some((_, job)) = &self.summary else {
            return;
        };
        let s = match job.ready() {
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Comparing…").color(p.faint));
                });
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(p.red));
                return;
            }
            Some(Ok(s)) => s,
        };
        let mut swap = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if s.a == s.b {
                ui.label(
                    RichText::new("A and B are the same commit — nothing differs.")
                        .color(p.subtext),
                );
                return;
            }
            let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
            ui.label(RichText::new("B has").color(p.subtext));
            ui.label(RichText::new(commits(s.n_only_b)).strong().color(p.green));
            ui.label(RichText::new("A doesn't · A has").color(p.subtext));
            ui.label(RichText::new(commits(s.n_only_a)).strong().color(p.red));
            ui.label(RichText::new("B doesn't").color(p.subtext));
            match s.base {
                Some(base) => {
                    ui.label(RichText::new("· split at").color(p.subtext));
                    let r = ui.link(RichText::new(short(base)).monospace());
                    if r.on_hover_text(
                        "The merge-base: the newest commit both have — click to copy its SHA",
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(base.to_string());
                    }
                }
                None => {
                    ui.label(
                        RichText::new(
                            "· no common history — Since they split shows A → B directly",
                        )
                        .color(p.yellow),
                    );
                }
            }
            if s.n_only_b == 0 && s.n_only_a > 0 && self.mode == Mode::SinceSplit {
                ui.label(RichText::new("· B is behind A: nothing new on B.").color(p.yellow));
                if ui.small_button("Swap ⇄").clicked() {
                    swap = true;
                }
            }
        });
        if swap {
            std::mem::swap(&mut self.a, &mut self.b);
        }
    }

    // ------------------------------------------------------------- Files tab

    fn files_ui(&mut self, ui: &mut egui::Ui, out: &mut Vec<Out>) {
        let p = theme::pal(ui);
        // (field borrows, not `self` methods: the filter text below is edited meanwhile)
        let (a_oid, b_oid, key) = match self.summary.as_ref().and_then(|(_, j)| j.ready()) {
            Some(Ok(s)) => (s.a, s.b, (s.old_side(self.mode), s.b)),
            _ => return,
        };
        let Some(job) = self.files.iter().find(|(k, _)| *k == key).map(|(_, j)| j) else {
            return;
        };
        let files = match job.ready() {
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Diffing files…").color(p.faint));
                });
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(p.red));
                return;
            }
            Some(Ok(f)) => f,
        };
        if files.list.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No file differs").color(p.faint));
            });
            return;
        }
        let q = self.filter.trim().to_lowercase();
        let shown: Vec<usize> = (0..files.list.len())
            .filter(|&i| q.is_empty() || files.list[i].path.to_lowercase().contains(&q))
            .collect();
        // keep a file selected: the first one by default
        if self.file.as_ref().is_none_or(|f| !files.list.contains(f)) {
            self.file = shown.first().map(|&i| files.list[i].clone());
        }
        let mut pick = None;
        let mut menu: Option<MenuOut> = None;
        let selected = self.file.clone();
        let (total, added, removed, listed) =
            (files.total, files.added, files.removed, files.list.len());
        let list = &files.list;
        let repo = self.git.as_ref().ok().map(|g| &g.repo);
        egui::Panel::left(egui::Id::unique(("compare_files", &self.repo)))
            .resizable(true)
            .default_size(360.0)
            .size_range(220.0..=700.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter files…")
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{total} file{}", if total == 1 { "" } else { "s" }))
                            .small()
                            .color(p.subtext),
                    );
                    ui.label(RichText::new(format!("+{added}")).small().color(p.green));
                    ui.label(RichText::new(format!("−{removed}")).small().color(p.red));
                    if listed < total {
                        ui.label(
                            RichText::new(format!("· first {listed} listed"))
                                .small()
                                .color(p.yellow),
                        );
                    }
                });
                ui.add_space(2.0);
                egui::ScrollArea::vertical()
                    .id_salt("compare_file_list")
                    .auto_shrink(false)
                    .show_rows(ui, FILE_ROW, shown.len(), |ui, rows| {
                        for r in rows {
                            let f = &list[shown[r]];
                            let sel = selected.as_ref() == Some(f);
                            let resp = file_stat_row(ui, f, sel);
                            if resp.clicked() {
                                pick = Some(f.clone());
                            }
                            resp.context_menu(|ui| {
                                if let Some(repo) = repo {
                                    menu = side_menu(ui, repo, a_oid, b_oid, f);
                                }
                            });
                        }
                    });
            });
        if let Some(f) = pick {
            self.file = Some(f);
        }
        let Some(f) = self.file.clone() else {
            return;
        };
        let dkey = (key, f.path.clone());
        if self.file_diff.as_ref().is_none_or(|(k, _)| *k != dkey) {
            let d = match repo {
                Some(r) => file_diff(r, key.0, key.1, &f, 3),
                None => Err("Repository not open".into()),
            };
            self.file_diff = Some((dkey, d));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            diff_header(
                ui,
                &f.path,
                f.old_path.as_deref(),
                Some((f.added, f.removed)),
            );
            if let Some(repo) = repo {
                ui.horizontal(|ui| {
                    let more = ui.small_button("Actions ▾");
                    egui::Popup::menu(&more).show(|ui| {
                        ui.set_min_width(260.0);
                        menu = side_menu(ui, repo, a_oid, b_oid, &f);
                    });
                });
            }
            ui.add_space(2.0);
            match self.file_diff.as_ref().map(|d| &d.1) {
                Some(Ok(d)) => diff_body(ui, d, &f.path),
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(p.red));
                }
                None => {}
            }
        });
        if let Some(m) = menu {
            out.push(m.into_out(&self.repo));
        }
    }

    // ------------------------------------------------------------- Commits tab

    fn commits_ui(&mut self, ui: &mut egui::Ui, out: &mut Vec<Out>) {
        let p = theme::pal(ui);
        let s = match self.summary.as_ref().and_then(|(_, j)| j.ready()) {
            Some(Ok(s)) => s,
            _ => return,
        };
        // rows: header B, B's commits (or "none"), header A, A's commits (or "none")
        let mut rows: Vec<CRow> = vec![CRow::Header(Side::B)];
        rows.extend((0..s.only_b.len()).map(|i| CRow::Commit(Side::B, i)));
        if s.only_b.is_empty() {
            rows.push(CRow::Empty(Side::B));
        }
        rows.push(CRow::Header(Side::A));
        rows.extend((0..s.only_a.len()).map(|i| CRow::Commit(Side::A, i)));
        if s.only_a.is_empty() {
            rows.push(CRow::Empty(Side::A));
        }
        let first = s.only_b.first().or(s.only_a.first()).map(|c| c.oid);
        let now = chrono::Utc::now().timestamp();
        let mut pick: Option<Oid> = None;
        let mut act: Option<Out> = None;
        let selected = self.commit;
        let repo_path = self.repo.clone();
        egui::Panel::left(egui::Id::unique(("compare_commits", &self.repo)))
            .resizable(true)
            .default_size(430.0)
            .size_range(260.0..=760.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("compare_commit_list")
                    .auto_shrink(false)
                    .show_rows(ui, COMMIT_ROW, rows.len(), |ui, range| {
                        for r in range {
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), COMMIT_ROW),
                                Sense::click(),
                            );
                            let painter = ui.painter_at(rect);
                            match rows[r] {
                                CRow::Header(side) => {
                                    let (n, shown, name, color) = match side {
                                        Side::B => (s.n_only_b, s.only_b.len(), "B", p.green),
                                        Side::A => (s.n_only_a, s.only_a.len(), "A", p.red),
                                    };
                                    let other = if side == Side::A { "B" } else { "A" };
                                    let mut t = format!("ONLY IN {name} · {n}  (not in {other})");
                                    if shown < n {
                                        t.push_str(&format!(" · newest {shown} listed"));
                                    }
                                    painter.text(
                                        pos2(rect.left() + 6.0, rect.bottom() - 9.0),
                                        egui::Align2::LEFT_BOTTOM,
                                        t,
                                        FontId::proportional(11.5),
                                        color,
                                    );
                                    painter.line_segment(
                                        [
                                            pos2(rect.left(), rect.bottom() - 3.0),
                                            pos2(rect.right(), rect.bottom() - 3.0),
                                        ],
                                        Stroke::new(1.0, theme::alpha(color, 0.4)),
                                    );
                                }
                                CRow::Empty(side) => {
                                    let t = match side {
                                        Side::B => "Nothing — A already has all of B",
                                        Side::A => "Nothing — B already has all of A",
                                    };
                                    painter.text(
                                        pos2(rect.left() + 10.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        t,
                                        FontId::proportional(12.5),
                                        p.faint,
                                    );
                                }
                                CRow::Commit(side, i) => {
                                    let c = match side {
                                        Side::B => &s.only_b[i],
                                        Side::A => &s.only_a[i],
                                    };
                                    let color = if side == Side::B { p.green } else { p.red };
                                    if selected == Some(c.oid) {
                                        painter.rect_filled(rect, 6.0, p.selection);
                                    } else if resp.hovered() {
                                        painter.rect_filled(rect, 6.0, p.hover);
                                    }
                                    painter.rect_filled(
                                        Rect::from_min_size(
                                            rect.left_top() + vec2(0.0, 6.0),
                                            vec2(3.0, COMMIT_ROW - 12.0),
                                        ),
                                        1.5,
                                        theme::alpha(color, 0.7),
                                    );
                                    painter.text(
                                        rect.left_top() + vec2(10.0, 5.0),
                                        egui::Align2::LEFT_TOP,
                                        &c.summary,
                                        FontId::proportional(13.0),
                                        if selected == Some(c.oid) {
                                            p.sel_text
                                        } else {
                                            p.text_strong
                                        },
                                    );
                                    painter.text(
                                        rect.left_top() + vec2(10.0, 22.0),
                                        egui::Align2::LEFT_TOP,
                                        format!(
                                            "{} · {} · {}",
                                            short(c.oid),
                                            c.author,
                                            crate::filehist::ago(now - c.when)
                                        ),
                                        FontId::proportional(11.0),
                                        p.faint,
                                    );
                                    if resp.clicked() {
                                        pick = Some(c.oid);
                                    }
                                    let oid = c.oid;
                                    resp.context_menu(|ui| {
                                        if ui.button("Show in History").clicked() {
                                            act = Some(Out::ShowCommit {
                                                repo: repo_path.clone(),
                                                oid,
                                            });
                                            ui.close();
                                        }
                                        if ui.button("Browse files at this commit").clicked() {
                                            act = Some(Out::Browse {
                                                repo: repo_path.clone(),
                                                rev: oid,
                                            });
                                            ui.close();
                                        }
                                        if ui.button("Copy SHA").clicked() {
                                            ui.ctx().copy_text(oid.to_string());
                                            ui.close();
                                        }
                                    });
                                }
                            }
                        }
                    });
            });
        out.extend(act);
        if let Some(oid) = pick {
            self.select_commit(oid);
        }
        if self.commit.is_none() {
            if let Some(oid) = first {
                self.select_commit(oid);
            }
        }
        let Some(oid) = self.commit else {
            return;
        };
        let mut pick_file = None;
        let mut menu: Option<Req> = None;
        let files = self.commit_files.clone();
        let current = self.commit_file.clone();
        let repo = self.git.as_ref().ok().map(|g| &g.repo);
        egui::Panel::left(egui::Id::unique(("compare_commit_files", &self.repo)))
            .resizable(true)
            .default_size(260.0)
            .size_range(160.0..=520.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{} file(s) changed", files.len()))
                        .small()
                        .color(p.subtext),
                );
                egui::ScrollArea::vertical()
                    .id_salt("compare_commit_file_list")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for f in &files {
                            let sel = current.as_deref() == Some(f.path.as_str());
                            let (r, _) = crate::views::file_row(ui, f, sel, None);
                            if r.clicked() {
                                pick_file = Some(f.path.clone());
                            }
                            r.context_menu(|ui| {
                                if let Some(repo) = repo {
                                    menu = crate::restore::file_menu(ui, repo, oid, &f.path, None);
                                }
                            });
                        }
                    });
            });
        if let Some(r) = menu {
            out.push(Out::File(self.repo.clone(), r));
        }
        if let Some(path) = pick_file {
            self.commit_file = Some(path);
        }
        let Some(path) = self.commit_file.clone() else {
            return;
        };
        let key = (oid, path.clone());
        if self.commit_diff.as_ref().is_none_or(|(k, _)| *k != key) {
            let d = match &self.git {
                Ok(g) => g.diff(
                    &DiffTarget::Commit {
                        oid,
                        path: path.clone(),
                    },
                    3,
                ),
                Err(e) => Err(e.clone()),
            };
            self.commit_diff = Some((key, d));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let counts = self
                .commit_diff
                .as_ref()
                .and_then(|(_, d)| d.as_ref().ok())
                .map(|d| (d.added, d.removed));
            diff_header(ui, &path, None, counts);
            ui.add_space(2.0);
            match self.commit_diff.as_ref().map(|d| &d.1) {
                Some(Ok(d)) => diff_body(ui, d, &path),
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(p.red));
                }
                None => {}
            }
        });
    }

    fn select_commit(&mut self, oid: Oid) {
        self.commit = Some(oid);
        self.commit_files = match &self.git {
            Ok(g) => g.commit_files(oid).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        self.commit_file = self.commit_files.first().map(|f| f.path.clone());
        self.commit_diff = None;
    }
}

#[derive(Clone, Copy)]
enum CRow {
    Header(Side),
    Commit(Side, usize),
    Empty(Side),
}

/// A file of the Files tab: kind badge, name, folder, +/− counts.
fn file_stat_row(ui: &mut egui::Ui, f: &FileStat, selected: bool) -> egui::Response {
    let p = theme::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), FILE_ROW), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 5.0, p.selection);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, p.hover);
    }
    let kc = crate::views::kind_color(p, f.kind);
    let badge = Rect::from_min_size(
        pos2(rect.left() + 4.0, rect.center().y - 9.0),
        vec2(18.0, 18.0),
    );
    painter.rect_filled(badge, 5.0, theme::alpha(kc, 0.16));
    painter.text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        f.kind.letter(),
        FontId::monospace(11.0),
        kc,
    );
    // counts on the right, then the name and folder in what's left
    let font = FontId::monospace(11.0);
    let (right, cy) = (rect.right() - 6.0, rect.center().y);
    let cw = if f.binary {
        let g = painter.layout_no_wrap("bin".into(), font, p.faint);
        let w = g.size().x;
        painter.galley(pos2(right - w, cy - g.size().y / 2.0), g, p.faint);
        w
    } else {
        let mg = painter.layout_no_wrap(format!("−{}", f.removed), font.clone(), p.red);
        let pg = painter.layout_no_wrap(format!("+{}", f.added), font, p.green);
        let (mw, pw) = (mg.size().x, pg.size().x);
        painter.galley(pos2(right - mw, cy - mg.size().y / 2.0), mg, p.red);
        painter.galley(
            pos2(right - mw - 6.0 - pw, cy - pg.size().y / 2.0),
            pg,
            p.green,
        );
        mw + 6.0 + pw
    };
    let (dir, name) = match f.path.rsplit_once('/') {
        Some((d, n)) => (format!("  {d}/"), n.to_string()),
        None => (String::new(), f.path.clone()),
    };
    let mut job = egui::text::LayoutJob::default();
    let (base, weak) = if selected {
        (p.sel_text, p.text)
    } else {
        (p.text, p.faint)
    };
    job.append(
        &name,
        0.0,
        egui::TextFormat::simple(FontId::proportional(13.0), base),
    );
    job.append(
        &dir,
        0.0,
        egui::TextFormat::simple(FontId::proportional(12.0), weak),
    );
    let text_rect = Rect::from_min_max(
        pos2(badge.right() + 8.0, rect.top()),
        pos2(rect.right() - 14.0 - cw, rect.bottom()),
    );
    let g = ui.painter().layout_job(job);
    ui.painter_at(text_rect).galley(
        pos2(text_rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    let tip = match &f.old_path {
        Some(o) => format!("{o} → {}", f.path),
        None => f.path.clone(),
    };
    resp.on_hover_text(tip)
}

/// Path (folder faint, name strong) and +/− counts above a diff.
fn diff_header(ui: &mut egui::Ui, path: &str, old: Option<&str>, counts: Option<(usize, usize)>) {
    let p = theme::pal(ui);
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n.to_string()),
        None => (String::new(), path.to_string()),
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if let Some(o) = old {
            ui.label(
                RichText::new(format!("{o}  →  "))
                    .monospace()
                    .color(p.faint),
            );
        }
        ui.label(RichText::new(dir).monospace().color(p.faint));
        ui.label(
            RichText::new(name)
                .monospace()
                .strong()
                .color(p.text_strong),
        );
        if let Some((a, r)) = counts {
            ui.add_space(12.0);
            ui.label(RichText::new(format!("+{a}")).monospace().color(p.green));
            ui.add_space(6.0);
            ui.label(RichText::new(format!("−{r}")).monospace().color(p.red));
        }
    });
}

fn diff_body(ui: &mut egui::Ui, d: &FileDiff, path: &str) {
    let p = theme::pal(ui);
    if d.truncated {
        ui.label(
            RichText::new("Diff truncated — the file changed too much to show it all")
                .small()
                .color(p.yellow),
        );
    }
    if !d.binary && d.lines.is_empty() {
        ui.label(RichText::new("No textual change (mode change or empty file)").color(p.faint));
        return;
    }
    // a scroll position per file: a newly picked file starts at the top
    ui.push_id(("compare_diff", path), |ui| {
        crate::filehist::diff_rows(ui, d, p)
    });
}

/// A request from a Files-tab menu (A / B side of a file).
enum MenuOut {
    Req(Req),
    History(String, Oid),
}

impl MenuOut {
    fn into_out(self, repo: &Path) -> Out {
        match self {
            MenuOut::Req(r) => Out::File(repo.to_path_buf(), r),
            MenuOut::History(path, rev) => Out::History {
                repo: repo.to_path_buf(),
                path,
                blame: false,
                rev: Some(rev),
            },
        }
    }
}

/// Restore / save / open A's or B's version of a compared file.
fn side_menu(
    ui: &mut egui::Ui,
    repo: &Repository,
    a: Oid,
    b: Oid,
    f: &FileStat,
) -> Option<MenuOut> {
    use crate::restore::{exists_at, open_version, restore_req, save_as};
    let a_path = f.old_path.as_deref().unwrap_or(&f.path);
    let in_a = exists_at(repo, a, a_path);
    let in_b = exists_at(repo, b, &f.path);
    let mut out = None;
    if ui
        .add_enabled(
            in_b,
            egui::Button::new("Restore B's version to working copy"),
        )
        .on_disabled_hover_text("B doesn't have this file")
        .clicked()
    {
        out = Some(MenuOut::Req(restore_req(repo, b, short(b), &f.path)));
        ui.close();
    }
    let a_same_path = a_path == f.path;
    if ui
        .add_enabled(
            in_a && a_same_path,
            egui::Button::new("Restore A's version to working copy"),
        )
        .on_disabled_hover_text(if a_same_path {
            "A doesn't have this file"
        } else {
            "A has it under another name — Save or Open A's version instead"
        })
        .clicked()
    {
        out = Some(MenuOut::Req(restore_req(repo, a, short(a), &f.path)));
        ui.close();
    }
    ui.separator();
    for (side, rev, path, ok) in [("B", b, f.path.as_str(), in_b), ("A", a, a_path, in_a)] {
        if ui
            .add_enabled(ok, egui::Button::new(format!("Open {side}'s version")))
            .clicked()
        {
            ui.close();
            out = Some(MenuOut::Req(open_version(repo, rev, path)));
        }
        if ui
            .add_enabled(ok, egui::Button::new(format!("Save {side}'s version as…")))
            .clicked()
        {
            ui.close();
            out = save_as(repo, rev, path).map(MenuOut::Req);
        }
    }
    ui.separator();
    if ui
        .add_enabled(in_b, egui::Button::new("File history (as of B)"))
        .clicked()
    {
        out = Some(MenuOut::History(f.path.clone(), b));
        ui.close();
    }
    out
}

// ---------------------------------------------------------------------------
// The app's Compare / Browse windows
// ---------------------------------------------------------------------------

/// What a view asks to open (via `Action::CompareBrowse`).
pub enum Open {
    /// Compare A with B (None = pick it in the window).
    Compare {
        a: Option<String>,
        b: Option<String>,
    },
    /// Browse the files of a commit (and select `path`).
    Browse { rev: Oid, path: Option<String> },
}

#[derive(Default)]
pub struct Windows {
    pub compares: Vec<Compare>,
    pub browsers: Vec<crate::browse::Browser>,
}

impl Windows {
    /// One Compare window per repository: opening again changes its A / B.
    pub fn open_compare(&mut self, tab: &RepoTab, a: Option<String>, b: Option<String>) {
        match self.compares.iter_mut().find(|c| c.repo == tab.path) {
            Some(c) => c.set(tab, a, b),
            None => self.compares.push(Compare::new(tab, a, b)),
        }
    }

    pub fn open_browse(&mut self, repo: &Path, rev: Oid, path: Option<&str>) {
        self.browsers.retain(|b| !(b.repo == repo && b.rev == rev));
        let mut b = crate::browse::Browser::open(repo, rev);
        if let Some(p) = path {
            b.reveal(p);
        }
        self.browsers.push(b);
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> Vec<Out> {
        let mut out = Vec::new();
        self.compares.retain_mut(|c| c.ui(ctx, &mut out));
        self.browsers.retain_mut(|b| b.ui(ctx, &mut out));
        out
    }
}

// ---------------------------------------------------------------------------
// Menu items the views add
// ---------------------------------------------------------------------------

fn compare(actions: &mut Vec<Action>, a: Option<String>, b: Option<String>) {
    actions.push(Action::CompareBrowse(Open::Compare { a, b }));
}

/// Palette "Compare…": the current branch (B) against the default branch (A); on the default
/// branch itself, pick B.
pub fn palette_action(tab: &RepoTab) -> Action {
    let current = if tab.refs.head_detached {
        tab.refs.head_oid.map(|o| o.to_string())
    } else {
        tab.refs.head_name.clone()
    };
    let base = default_base(tab);
    let open = match (base, current) {
        (Some(base), Some(cur)) if base != cur => Open::Compare {
            a: Some(base),
            b: Some(cur),
        },
        (_, cur) => Open::Compare { a: cur, b: None },
    };
    Action::CompareBrowse(open)
}

/// Extra items of the History commit menu: Compare these two / with the current branch /
/// with…, Browse files.
pub fn commit_menu(ui: &mut egui::Ui, tab: &RepoTab, oid: Oid, actions: &mut Vec<Action>) {
    ui.separator();
    let sha = oid.to_string();
    if tab.commit_picks.len() == 2 && tab.commit_picks.contains(&oid) {
        let (a, b) = pair_order(&tab.commits, tab.commit_picks[0], tab.commit_picks[1]);
        if ui
            .button(RichText::new("Compare these two").strong())
            .on_hover_text(format!("{} (A, older) ↔ {} (B)", short(a), short(b)))
            .clicked()
        {
            compare(actions, Some(a.to_string()), Some(b.to_string()));
            ui.close();
        }
    }
    let current = tab
        .refs
        .head_name
        .clone()
        .filter(|_| !tab.refs.head_detached);
    if let Some(cur) = current.filter(|_| tab.refs.head_oid != Some(oid)) {
        if ui
            .button(format!("Compare with {cur}"))
            .on_hover_text(format!("Everything {cur} changed since this commit"))
            .clicked()
        {
            compare(actions, Some(sha.clone()), Some(cur));
            ui.close();
        }
    }
    if ui
        .button("Compare with…")
        .on_hover_text(format!(
            "Pick a branch, tag or commit to compare with — {} picks two commits",
            theme::shortcut("click")
        ))
        .clicked()
    {
        compare(actions, Some(sha), None);
        ui.close();
    }
    if ui
        .button("Browse files at this commit")
        .on_hover_text("Every file as it was in this commit")
        .clicked()
    {
        actions.push(Action::CompareBrowse(Open::Browse {
            rev: oid,
            path: None,
        }));
        ui.close();
    }
}

/// Extra items of a branch / tag menu.
pub fn ref_menu(
    ui: &mut egui::Ui,
    name: &str,
    target: Option<Oid>,
    current: Option<&str>,
    actions: &mut Vec<Action>,
) {
    ui.separator();
    if let Some(cur) = current.filter(|c| *c != name) {
        if ui
            .button(format!("Compare with {cur}"))
            .on_hover_text(format!(
                "What {name} has that {cur} doesn't — its changes since they split"
            ))
            .clicked()
        {
            compare(actions, Some(cur.to_string()), Some(name.to_string()));
            ui.close();
        }
    }
    if ui
        .button("Compare with…")
        .on_hover_text(format!("Pick what to compare {name} with"))
        .clicked()
    {
        compare(actions, None, Some(name.to_string()));
        ui.close();
    }
    if let Some(oid) = target {
        if ui
            .button("Browse files")
            .on_hover_text(format!("Every file as it is in {name}"))
            .clicked()
        {
            actions.push(Action::CompareBrowse(Open::Browse {
                rev: oid,
                path: None,
            }));
            ui.close();
        }
    }
}

/// ⌘/Ctrl-click in History: add / remove a commit from the picked ones (the selected commit
/// is the first pick).
pub fn toggle_pick(tab: &mut RepoTab, oid: Oid) {
    if tab.commit_picks.is_empty() {
        if let Some(s) = tab.selected_commit.filter(|s| *s != oid) {
            tab.commit_picks.push(s);
        }
    }
    match tab.commit_picks.iter().position(|o| *o == oid) {
        Some(i) => {
            tab.commit_picks.remove(i);
        }
        None => {
            tab.commit_picks.push(oid);
            tab.select_commit(oid);
        }
    }
}

/// "2 commits picked · Compare these two · Clear" above the commit list.
pub fn picked_bar(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if tab.commit_picks.len() < 2 {
        return;
    }
    let p = theme::pal(ui);
    let mut clear = false;
    egui::Frame::new()
        .fill(theme::alpha(p.accent, 0.16))
        .stroke(Stroke::new(1.0, theme::alpha(p.accent, 0.45)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let n = tab.commit_picks.len();
                ui.label(RichText::new(format!("{n} commits picked")).strong());
                if n == 2 {
                    if ui
                        .button(RichText::new("Compare these two").strong())
                        .clicked()
                    {
                        let (a, b) =
                            pair_order(&tab.commits, tab.commit_picks[0], tab.commit_picks[1]);
                        compare(actions, Some(a.to_string()), Some(b.to_string()));
                    }
                } else {
                    ui.label(RichText::new("pick exactly two to compare").color(p.subtext));
                }
                if ui.button("Clear").clicked() {
                    clear = true;
                }
                ui.label(
                    RichText::new(format!(
                        "{} adds or removes · Esc clears",
                        theme::shortcut("click")
                    ))
                    .small()
                    .color(p.subtext),
                );
            });
        });
    ui.add_space(4.0);
    let esc = ui.ctx().memory(|m| m.focused().is_none())
        && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if clear || esc {
        tab.commit_picks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::run_git;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
    }

    /// main: base → m1 (edits a.txt, adds main.txt); feature (from base): f1 (adds f.txt),
    /// f2 (edits a.txt differently, renames old.txt → new.txt).
    fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(
            d.join("old.txt"),
            "a long enough line so rename detection works\nsecond line\nthird line\n",
        )
        .unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        fs::write(d.join("f.txt"), "feature\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "f1"]);
        fs::write(d.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        git(d, &["mv", "old.txt", "new.txt"]);
        git(d, &["commit", "-q", "-am", "f2"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "zero\none\ntwo\nthree\n").unwrap();
        fs::write(d.join("main.txt"), "main only\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "m1"]);
        t
    }

    fn paths(f: &Files) -> Vec<(String, ChangeKind)> {
        let mut v: Vec<_> = f.list.iter().map(|f| (f.path.clone(), f.kind)).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    #[test]
    fn only_in_each_side_and_merge_base() {
        let t = setup();
        let r = Repository::open(t.path()).unwrap();
        let (a, b) = (
            resolve(&r, "main").unwrap(),
            resolve(&r, "feature").unwrap(),
        );
        let s = summary(&r, a, b).unwrap();
        let subj = |v: &[CommitRow]| v.iter().map(|c| c.summary.clone()).collect::<Vec<_>>();
        assert_eq!(subj(&s.only_b), ["f2", "f1"]);
        assert_eq!(subj(&s.only_a), ["m1"]);
        assert_eq!((s.n_only_b, s.n_only_a), (2, 1));
        assert_eq!(s.base, Some(resolve(&r, "main~1").unwrap()));
        // the same commit twice: nothing on either side
        let same = summary(&r, a, a).unwrap();
        assert!(same.only_a.is_empty() && same.only_b.is_empty());
        assert!(resolve(&r, "nope").is_err());
        assert!(resolve(&r, "  ").is_err());
        assert_eq!(resolve(&r, "feature~1").unwrap(), s.only_b[1].oid);
    }

    #[test]
    fn since_split_lists_only_b_changes_direct_lists_everything() {
        let t = setup();
        let r = Repository::open(t.path()).unwrap();
        let (a, b) = (
            resolve(&r, "main").unwrap(),
            resolve(&r, "feature").unwrap(),
        );
        let s = summary(&r, a, b).unwrap();

        let split = files(&r, s.old_side(Mode::SinceSplit), b, MAX_FILES).unwrap();
        assert_eq!(
            paths(&split),
            [
                ("a.txt".to_string(), ChangeKind::Modified),
                ("f.txt".to_string(), ChangeKind::Added),
                ("new.txt".to_string(), ChangeKind::Renamed),
            ]
        );
        let renamed = split.list.iter().find(|f| f.path == "new.txt").unwrap();
        assert_eq!(renamed.old_path.as_deref(), Some("old.txt"));
        let a_txt = split.list.iter().find(|f| f.path == "a.txt").unwrap();
        assert_eq!((a_txt.added, a_txt.removed), (2, 1));

        // directly: main's own main.txt shows as deleted on B
        let direct = files(&r, s.old_side(Mode::Direct), b, MAX_FILES).unwrap();
        assert_eq!(
            paths(&direct),
            [
                ("a.txt".to_string(), ChangeKind::Modified),
                ("f.txt".to_string(), ChangeKind::Added),
                ("main.txt".to_string(), ChangeKind::Deleted),
                ("new.txt".to_string(), ChangeKind::Renamed),
            ]
        );
        let a_direct = direct.list.iter().find(|f| f.path == "a.txt").unwrap();
        assert_eq!((a_direct.added, a_direct.removed), (2, 2));

        // capped
        let capped = files(&r, a, b, 2).unwrap();
        assert_eq!((capped.list.len(), capped.total), (2, 4));

        // one file's diff, rename included
        let d = file_diff(&r, s.old_side(Mode::SinceSplit), b, a_txt, 3).unwrap();
        let added: Vec<&str> = d
            .lines
            .iter()
            .filter(|l| l.kind == crate::git::LineKind::Added)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(added, ["TWO", "four"]);
        let d = file_diff(&r, s.old_side(Mode::SinceSplit), b, renamed, 3).unwrap();
        assert_eq!(d.new_path, b"new.txt");
        assert_eq!(d.old_path, b"old.txt");
        assert!(d.lines.is_empty(), "a pure rename has no line changes");
    }

    #[test]
    fn unrelated_histories_fall_back_to_direct() {
        let t = setup();
        let d = t.path();
        git(d, &["checkout", "-q", "--orphan", "other"]);
        git(d, &["rm", "-q", "-rf", "."]);
        fs::write(d.join("z.txt"), "z\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "orphan"]);
        let r = Repository::open(d).unwrap();
        let (a, b) = (resolve(&r, "main").unwrap(), resolve(&r, "other").unwrap());
        let s = summary(&r, a, b).unwrap();
        assert_eq!(s.base, None);
        assert_eq!(s.old_side(Mode::SinceSplit), a);
        assert_eq!((s.n_only_b, s.n_only_a), (1, 2));
    }

    #[test]
    fn fuzzy_matches_put_exact_names_first() {
        let c = |label: &str, kind| Cand {
            label: label.into(),
            detail: String::new(),
            spec: label.into(),
            kind,
        };
        let cands = vec![
            c("main", CandKind::Head),
            c("feature/payment", CandKind::Local),
            c("origin/main", CandKind::Remote),
            c("v1.0", CandKind::Tag),
            Cand {
                label: "abc1234".into(),
                detail: "Fix the main loop".into(),
                spec: "abc1234".into(),
                kind: CandKind::Commit,
            },
        ];
        assert_eq!(matches(&cands, "", 10), [0, 1, 2, 3, 4]);
        assert_eq!(matches(&cands, "", 2), [0, 1]);
        let m = matches(&cands, "main", 10);
        assert_eq!(m[0], 0);
        assert!(m.contains(&2) && m.contains(&4));
        assert!(!m.contains(&1));
        assert_eq!(matches(&cands, "fpay", 10), [1]);
        assert!(matches(&cands, "zzz", 10).is_empty());
    }

    #[test]
    fn pair_order_puts_the_older_commit_first() {
        let mk = |n: u8| CommitInfo {
            oid: Oid::from_bytes(&[n; 20]).unwrap(),
            short: String::new(),
            summary: String::new(),
            message: String::new(),
            author: String::new(),
            email: String::new(),
            committer: String::new(),
            time: 0,
            offset_min: 0,
            parents: Vec::new(),
        };
        let list = vec![mk(3), mk(2), mk(1)]; // newest first
        let (o1, o3) = (list[2].oid, list[0].oid);
        assert_eq!(pair_order(&list, o3, o1), (o1, o3));
        assert_eq!(pair_order(&list, o1, o3), (o1, o3));
    }
}
