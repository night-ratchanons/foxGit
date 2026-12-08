//! File history + blame (diff header → History / Blame): a window with every commit that changed
//! a file (following renames; merges only when they changed it themselves) and the file's diff in
//! the picked commit, and a blame of the file at HEAD — who changed each line and when, coloured
//! by age, click → that commit. Both read with libgit2 on a thread.

use crate::git::{DiffTarget, FileDiff, LineKind, Repo};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense};
use git2::{Oid, Repository};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

/// Commits walked / listed at most.
const MAX_WALK: usize = 200_000;
const MAX_LIST: usize = 3_000;
const ROW: f32 = 18.0;

#[derive(Clone, Debug)]
pub struct FileCommit {
    pub oid: Oid,
    /// The file's path in that commit (it may have been renamed since).
    pub path: String,
    pub subject: String,
    pub author: String,
    pub when: i64,
}

#[derive(Clone, Debug)]
pub struct BlameHunk {
    pub oid: Oid,
    pub author: String,
    pub when: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct Blame {
    pub lines: Vec<String>,
    /// Per line: index into `hunks`.
    pub line_hunk: Vec<usize>,
    pub hunks: Vec<BlameHunk>,
    /// Syntax colours per line (empty when off / unknown language).
    pub syntax: Vec<crate::highlight::LineSpans>,
}

fn tree_entry(tree: &git2::Tree, path: &str) -> Option<Oid> {
    tree.get_path(Path::new(path)).ok().map(|e| e.id())
}

/// Commits that changed `path` up to HEAD.
#[cfg(test)]
pub fn file_log(repo: &Repository, path: &str) -> Result<Vec<FileCommit>, String> {
    file_log_from(repo, path, None)
}

/// Commits that changed `path`, newest first, following renames; walked from commit `start`
/// (None = HEAD).
pub fn file_log_from(
    repo: &Repository,
    path: &str,
    start: Option<Oid>,
) -> Result<Vec<FileCommit>, String> {
    let e = |e: git2::Error| e.message().to_string();
    let mut walk = repo.revwalk().map_err(e)?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(e)?;
    match start {
        Some(oid) => walk.push(oid).map_err(e)?,
        None => walk.push_head().map_err(e)?,
    }
    let mut path = path.to_string();
    let mut out = Vec::new();
    for oid in walk.flatten().take(MAX_WALK) {
        let Ok(c) = repo.find_commit(oid) else {
            continue;
        };
        let Ok(tree) = c.tree() else {
            continue;
        };
        let mine = tree_entry(&tree, &path);
        let parents: Vec<Option<Oid>> = c
            .parents()
            .map(|p| p.tree().ok().and_then(|t| tree_entry(&t, &path)))
            .collect();
        let changed = if parents.is_empty() {
            mine.is_some()
        } else {
            // like git log: a merge counts only when it differs from every parent
            parents.iter().all(|p| *p != mine)
        };
        if !changed {
            continue;
        }
        out.push(FileCommit {
            oid,
            path: path.clone(),
            subject: c.summary().ok().flatten().unwrap_or("").to_string(),
            author: c.author().name().unwrap_or("").to_string(),
            when: c.time().seconds(),
        });
        if out.len() >= MAX_LIST {
            break;
        }
        // added here: was it renamed from somewhere?
        if mine.is_some() && parents.first() == Some(&None) {
            if let Some(old) = renamed_from(repo, &c, &path) {
                path = old;
            }
        }
    }
    Ok(out)
}

fn renamed_from(repo: &Repository, c: &git2::Commit, path: &str) -> Option<String> {
    let parent = c.parent(0).ok()?.tree().ok()?;
    let tree = c.tree().ok()?;
    let mut diff = repo
        .diff_tree_to_tree(Some(&parent), Some(&tree), None)
        .ok()?;
    let mut find = git2::DiffFindOptions::new();
    find.renames(true);
    diff.find_similar(Some(&mut find)).ok()?;
    diff.deltas().find_map(|d| {
        let new = d.new_file().path()?.to_string_lossy().replace('\\', "/");
        (d.status() == git2::Delta::Renamed && new == path)
            .then(|| {
                d.old_file()
                    .path()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            })
            .flatten()
    })
}

/// Blame of `path` at HEAD.
#[cfg(test)]
pub fn blame(repo: &Repository, path: &str) -> Result<Blame, String> {
    blame_at(repo, path, None)
}

/// Blame of `path` as it was in commit `rev` (None = HEAD).
pub fn blame_at(repo: &Repository, path: &str, rev: Option<Oid>) -> Result<Blame, String> {
    let e = |e: git2::Error| e.message().to_string();
    let head = match rev {
        Some(oid) => repo.find_commit(oid).and_then(|c| c.tree()).map_err(e)?,
        None => repo.head().and_then(|h| h.peel_to_tree()).map_err(e)?,
    };
    let entry = head.get_path(Path::new(path)).map_err(|_| match rev {
        Some(oid) => format!("{path} isn't in {}", &oid.to_string()[..7]),
        None => format!("{path} isn't in the last commit yet"),
    })?;
    let blob = repo.find_blob(entry.id()).map_err(e)?;
    if blob.is_binary() {
        return Err("A binary file has no lines to blame.".into());
    }
    let text = String::from_utf8_lossy(blob.content());
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let mut opts = git2::BlameOptions::new();
    if let Some(oid) = rev {
        opts.newest_commit(oid);
    }
    let b = repo
        .blame_file(Path::new(path), Some(&mut opts))
        .map_err(e)?;
    let mut out = Blame {
        line_hunk: vec![0; lines.len()],
        lines,
        ..Default::default()
    };
    for h in b.iter() {
        let oid = h.final_commit_id();
        let sig = h.final_signature();
        let subject = repo
            .find_commit(oid)
            .ok()
            .and_then(|c| c.summary().ok().flatten().map(String::from))
            .unwrap_or_default();
        out.hunks.push(BlameHunk {
            oid,
            author: sig
                .as_ref()
                .and_then(|s| s.name().ok())
                .unwrap_or("")
                .to_string(),
            when: sig.as_ref().map_or(0, |s| s.when().seconds()),
            subject,
        });
        let idx = out.hunks.len() - 1;
        let start = h.final_start_line().saturating_sub(1);
        for l in start..(start + h.lines_in_hunk()).min(out.line_hunk.len()) {
            out.line_hunk[l] = idx;
        }
    }
    Ok(out)
}

/// [`blame`] with syntax colours (on the loading thread).
fn blame_colored(repo: &Repository, path: &str, rev: Option<Oid>) -> Result<Blame, String> {
    let mut b = blame_at(repo, path, rev)?;
    b.syntax = crate::highlight::text_lines(path, &b.lines);
    Ok(b)
}

enum State<T> {
    Loading(Receiver<Result<T, String>>),
    Ready(Result<T, String>),
}

impl<T> State<T> {
    fn poll(&mut self) {
        if let State::Loading(rx) = self {
            if let Ok(r) = rx.try_recv() {
                *self = State::Ready(r);
            }
        }
    }
}

fn load<T: Send + 'static>(
    repo: &Path,
    path: &str,
    ctx: &egui::Context,
    f: impl FnOnce(&Repository, &str) -> Result<T, String> + Send + 'static,
) -> State<T> {
    let (tx, rx) = channel();
    let (repo, path, ctx) = (repo.to_path_buf(), path.to_string(), ctx.clone());
    std::thread::spawn(move || {
        let r = Repository::open(&repo)
            .map_err(|e| e.message().to_string())
            .and_then(|r| f(&r, &path));
        let _ = tx.send(r);
        ctx.request_repaint();
    });
    State::Loading(rx)
}

pub struct FileHistory {
    pub repo: PathBuf,
    path: String,
    /// History / blame as of this commit (None = HEAD).
    rev: Option<Oid>,
    /// Restore / save requests from the commit menu, for the app.
    pub out: Vec<crate::restore::Out>,
    blame_tab: bool,
    log: State<Vec<FileCommit>>,
    blame: Option<State<Blame>>,
    selected: Option<usize>,
    diff: Option<(Oid, Result<FileDiff, String>)>,
    open: bool,
}

impl FileHistory {
    pub fn open(repo: &Path, path: &str, blame_tab: bool, ctx: &egui::Context) -> Self {
        Self::open_at(repo, path, blame_tab, None, ctx)
    }

    /// History / blame of `path` as of commit `rev` (None = HEAD).
    pub fn open_at(
        repo: &Path,
        path: &str,
        blame_tab: bool,
        rev: Option<Oid>,
        ctx: &egui::Context,
    ) -> Self {
        let mut s = Self {
            repo: repo.to_path_buf(),
            path: path.to_string(),
            rev,
            out: Vec::new(),
            blame_tab,
            log: load(repo, path, ctx, move |r, p| file_log_from(r, p, rev)),
            blame: None,
            selected: Some(0),
            diff: None,
            open: true,
        };
        if blame_tab {
            s.blame = Some(load(repo, path, ctx, move |r, p| blame_colored(r, p, rev)));
        }
        s
    }

    pub fn is_for(&self, path: &str) -> bool {
        self.is_for_at(path, None)
    }

    pub fn is_for_at(&self, path: &str, rev: Option<Oid>) -> bool {
        self.path == path && self.rev == rev
    }

    /// `false` when closed.
    pub fn ui(&mut self, ctx: &egui::Context) -> bool {
        self.log.poll();
        if let Some(b) = &mut self.blame {
            b.poll();
        }
        let p = theme::palette(ctx.global_style().visuals.dark_mode);
        let mut open = self.open;
        let name = self
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&self.path)
            .to_string();
        let at = self
            .rev
            .map(|o| format!(" at {}", &o.to_string()[..7]))
            .unwrap_or_default();
        egui::Window::new(format!("{name} — history{at}"))
            .id(egui::Id::unique((
                "filehist", &self.repo, &self.path, self.rev,
            )))
            .open(&mut open)
            .default_size([1000.0, 640.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let mut idx = usize::from(self.blame_tab);
                    if theme::segmented(ui, &["History", "Blame"], &mut idx) {
                        self.blame_tab = idx == 1;
                        if self.blame_tab && self.blame.is_none() {
                            let rev = self.rev;
                            self.blame = Some(load(&self.repo, &self.path, ctx, move |r, p| {
                                blame_colored(r, p, rev)
                            }));
                        }
                    }
                    ui.label(RichText::new(&self.path).monospace().color(p.subtext));
                });
                ui.add_space(6.0);
                if self.blame_tab {
                    self.blame_ui(ui, p);
                } else {
                    self.history_ui(ui, p);
                }
            });
        self.open = open;
        open
    }

    fn history_ui(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let list = match &self.log {
            State::Loading(_) => {
                ui.add(egui::Spinner::new());
                return;
            }
            State::Ready(Err(e)) => {
                ui.label(RichText::new(e).color(p.red));
                return;
            }
            State::Ready(Ok(l)) => l,
        };
        if list.is_empty() {
            ui.label(RichText::new("No commits changed this file yet.").color(p.faint));
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let mut pick = None;
        let mut menu_req = None;
        egui::Panel::left(egui::Id::unique(("filehist_list", &self.path)))
            .resizable(true)
            .default_size(340.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}{} commit{}",
                        list.len(),
                        if list.len() >= MAX_LIST { "+" } else { "" },
                        if list.len() == 1 { "" } else { "s" }
                    ))
                    .small()
                    .color(p.faint),
                );
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(
                    ui,
                    40.0,
                    list.len(),
                    |ui, rows| {
                        for i in rows {
                            let c = &list[i];
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 40.0),
                                Sense::click(),
                            );
                            let painter = ui.painter_at(rect);
                            if self.selected == Some(i) {
                                painter.rect_filled(rect, 6.0, p.selection);
                            } else if resp.hovered() {
                                painter.rect_filled(rect, 6.0, p.hover);
                            }
                            painter.text(
                                rect.left_top() + vec2(8.0, 6.0),
                                egui::Align2::LEFT_TOP,
                                &c.subject,
                                FontId::proportional(13.0),
                                p.text_strong,
                            );
                            let mut sub = format!(
                                "{} · {} · {}",
                                &c.oid.to_string()[..7],
                                c.author,
                                ago(now - c.when)
                            );
                            if c.path != self.path {
                                sub.push_str(&format!(" · was {}", c.path));
                            }
                            painter.text(
                                rect.left_top() + vec2(8.0, 23.0),
                                egui::Align2::LEFT_TOP,
                                sub,
                                FontId::proportional(11.0),
                                p.faint,
                            );
                            if resp.clicked() {
                                pick = Some(i);
                            }
                            resp.context_menu(|ui| {
                                let Ok(repo) = Repository::open(&self.repo) else {
                                    return;
                                };
                                let renamed = (c.path != self.path).then_some(self.path.as_str());
                                menu_req =
                                    crate::restore::file_menu(ui, &repo, c.oid, &c.path, renamed);
                            });
                        }
                    },
                );
            });
        if let Some(r) = menu_req {
            self.out
                .push(crate::restore::Out::File(self.repo.clone(), r));
        }
        if let Some(i) = pick {
            self.selected = Some(i);
        }
        let Some(c) = self.selected.and_then(|i| list.get(i)).cloned() else {
            return;
        };
        let target = DiffTarget::Commit {
            oid: c.oid,
            path: c.path.clone(),
        };
        let ws = crate::diffopts::get().ignore_ws;
        let stale = self
            .diff
            .as_ref()
            .is_none_or(|(o, d)| *o != c.oid || d.as_ref().is_ok_and(|d| d.ignore_ws != ws));
        if stale {
            let d = Repo::open(&self.repo)
                .map_err(|e| e.to_string())
                .and_then(|r| r.diff_with(&target, 3, ws).map_err(|e| e.to_string()));
            self.diff = Some((c.oid, d));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&c.subject).strong().color(p.text_strong));
                if ui
                    .small_button("Copy SHA")
                    .on_hover_text(c.oid.to_string())
                    .clicked()
                {
                    ui.ctx().copy_text(c.oid.to_string());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::diffopts::header_controls(ui);
                });
            });
            ui.add_space(4.0);
            match self.diff.as_ref().map(|d| &d.1) {
                Some(Ok(d)) => {
                    let syn = crate::highlight::for_diff(ui.ctx(), &self.repo, &target, d);
                    if crate::diffopts::get().split {
                        crate::splitdiff::show(
                            ui,
                            ("filehist", &self.path),
                            d,
                            syn.as_deref(),
                            None,
                        );
                    } else {
                        diff_rows(ui, d, p, syn.as_deref());
                    }
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(p.red));
                }
                None => {}
            }
        });
    }

    fn blame_ui(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let b = match &self.blame {
            None | Some(State::Loading(_)) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Blaming…").color(p.faint));
                });
                return;
            }
            Some(State::Ready(Err(e))) => {
                ui.label(RichText::new(e).color(p.red));
                return;
            }
            Some(State::Ready(Ok(b))) => b,
        };
        let now = chrono::Utc::now().timestamp();
        let oldest = b.hunks.iter().map(|h| h.when).min().unwrap_or(now);
        let span = (now - oldest).max(1) as f32;
        let digits = b.lines.len().to_string().len() as f32;
        let look = crate::codeline::Look::new(p, FontId::monospace(12.0));
        let syntax_on = crate::diffopts::get().syntax;
        let mut jump: Option<Oid> = None;
        egui::ScrollArea::both().auto_shrink(false).show_rows(
            ui,
            ROW,
            b.lines.len(),
            |ui, rows| {
                for i in rows {
                    let h = &b.hunks[b.line_hunk[i]];
                    let first = i == 0 || b.line_hunk[i - 1] != b.line_hunk[i];
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(900.0), ROW),
                        Sense::click(),
                    );
                    let painter = ui.painter_at(rect);
                    let gutter = 250.0;
                    // age bar: newer = brighter
                    let age = ((now - h.when) as f32 / span).clamp(0.0, 1.0);
                    let bar = lerp(p.accent, p.surface2, age);
                    painter.rect_filled(
                        egui::Rect::from_min_size(rect.left_top(), vec2(3.0, ROW)),
                        0.0,
                        bar,
                    );
                    if first {
                        painter.line_segment(
                            [rect.left_top(), rect.right_top()],
                            (1.0, theme::alpha(p.border, 0.6)),
                        );
                        let text = format!(
                            "{}  {}  {}",
                            &h.oid.to_string()[..7],
                            short(&h.author, 14),
                            ago(now - h.when)
                        );
                        painter.text(
                            pos2(rect.left() + 8.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            text,
                            FontId::monospace(11.0),
                            if resp.hovered() { p.text } else { p.subtext },
                        );
                    }
                    if resp.hovered() {
                        painter.rect_filled(
                            egui::Rect::from_min_size(rect.left_top(), vec2(gutter, ROW)),
                            0.0,
                            theme::alpha(p.hover, 0.6),
                        );
                    }
                    painter.text(
                        pos2(rect.left() + gutter + 6.0 + digits * 7.5, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        (i + 1).to_string(),
                        FontId::monospace(11.0),
                        p.faint,
                    );
                    crate::codeline::paint(
                        &painter,
                        rect,
                        rect.left() + gutter + 18.0 + digits * 7.5,
                        &crate::codeline::Line {
                            prefix: "",
                            text: &b.lines[i],
                            cr: false,
                            words: &[],
                            word_fill: Color32::TRANSPARENT,
                            spans: b
                                .syntax
                                .get(i)
                                .and_then(|s| s.as_deref())
                                .filter(|_| syntax_on),
                            base: p.text,
                        },
                        &look,
                    );
                    let resp = resp.on_hover_text(format!(
                        "{}\n{} · {}\n{}",
                        h.subject,
                        h.author,
                        ago(now - h.when),
                        h.oid
                    ));
                    if resp.clicked() {
                        jump = Some(h.oid);
                    }
                }
            },
        );
        if let Some(oid) = jump {
            if let State::Ready(Ok(list)) = &self.log {
                if let Some(i) = list.iter().position(|c| c.oid == oid) {
                    self.selected = Some(i);
                    self.blame_tab = false;
                }
            }
        }
    }
}

/// Read-only diff rows (line numbers, +/− tint, syntax colours), virtualized. Also used by
/// Compare.
pub fn diff_rows(
    ui: &mut egui::Ui,
    d: &FileDiff,
    p: &theme::Palette,
    syn: Option<&crate::highlight::DiffSyntax>,
) {
    if d.binary {
        ui.label(RichText::new("Binary file").color(p.faint));
        return;
    }
    let look = crate::codeline::Look::new(p, FontId::monospace(12.0));
    let char_w = 7.3;
    let max_cols = d
        .lines
        .iter()
        .map(|l| crate::codeline::columns(&l.text, look.tab))
        .max()
        .unwrap_or(0);
    let width = 100.0 + char_w * max_cols as f32;
    egui::ScrollArea::both()
        .auto_shrink(false)
        .show_rows(ui, ROW, d.lines.len(), |ui, rows| {
            for i in rows {
                let l = &d.lines[i];
                let (rect, _) = ui.allocate_exact_size(
                    vec2(ui.available_width().max(width), ROW),
                    Sense::hover(),
                );
                let painter = ui.painter_at(rect);
                let (bg, fg, sign) = match l.kind {
                    LineKind::Added => (theme::alpha(p.green, 0.14), p.text, "+ "),
                    LineKind::Removed => (theme::alpha(p.red, 0.14), p.text, "− "),
                    LineKind::Hunk => (theme::alpha(p.blue, 0.10), p.blue, ""),
                    LineKind::Context => (Color32::TRANSPARENT, p.text, "  "),
                    LineKind::Meta => (Color32::TRANSPARENT, p.subtext, "  "),
                };
                painter.rect_filled(rect, 0.0, bg);
                let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                painter.text(
                    pos2(rect.left() + 36.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    num(l.old_no),
                    FontId::monospace(11.0),
                    p.faint,
                );
                painter.text(
                    pos2(rect.left() + 74.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    num(l.new_no),
                    FontId::monospace(11.0),
                    p.faint,
                );
                if matches!(l.kind, LineKind::Hunk | LineKind::Meta) {
                    painter.text(
                        pos2(rect.left() + 82.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{sign}{}", l.text),
                        FontId::monospace(12.0),
                        fg,
                    );
                    continue;
                }
                crate::codeline::paint(
                    &painter,
                    rect,
                    rect.left() + 82.0,
                    &crate::codeline::Line {
                        prefix: sign,
                        text: &l.text,
                        cr: l.raw.ends_with(b"\r"),
                        words: d.words.get(i).map_or(&[], |w| &w[..]),
                        word_fill: if l.kind == LineKind::Added {
                            look.add_word
                        } else {
                            look.del_word
                        },
                        spans: syn.and_then(|s| s.line(i)),
                        base: fg,
                    },
                    &look,
                );
            }
        });
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn short(s: &str, n: usize) -> String {
    let c: String = s.chars().take(n).collect();
    format!("{c:<n$}")
}

pub fn ago(secs: i64) -> String {
    match secs.max(0) {
        0..=3599 => format!("{}m", secs.max(0) / 60),
        s @ 3600..=86_399 => format!("{}h", s / 3600),
        s @ 86_400..=5_183_999 => format!("{}d", s / 86_400),
        s @ 5_184_000..=63_071_999 => format!("{}mo", s / 2_592_000),
        s => format!("{}y", s / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_follows_renames_and_blame_names_lines() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let git = |args: &[&str], who: &str| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", who)
                .env("GIT_AUTHOR_EMAIL", "a@example.com")
                .env("GIT_COMMITTER_NAME", who)
                .env("GIT_COMMITTER_EMAIL", "a@example.com")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"], "A");
        std::fs::write(d.join("old.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
        git(&["add", "."], "A");
        git(&["commit", "-q", "-m", "add old"], "Ann");
        std::fs::write(d.join("other.txt"), "x\n").unwrap();
        git(&["add", "."], "A");
        git(&["commit", "-q", "-m", "unrelated"], "Ann");
        git(&["mv", "old.txt", "new.txt"], "A");
        git(&["commit", "-q", "-m", "rename"], "Bob");
        std::fs::write(d.join("new.txt"), "one\nTWO\nthree\nfour\nfive\n").unwrap();
        git(&["commit", "-q", "-am", "shout two"], "Cid");
        let repo = Repository::open(d).unwrap();
        let log = file_log(&repo, "new.txt").unwrap();
        let got: Vec<(&str, &str)> = log
            .iter()
            .map(|c| (c.subject.as_str(), c.path.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("shout two", "new.txt"),
                ("rename", "new.txt"),
                ("add old", "old.txt")
            ]
        );
        let b = blame(&repo, "new.txt").unwrap();
        assert_eq!(b.lines.len(), 5);
        let who = |l: usize| b.hunks[b.line_hunk[l]].author.as_str();
        assert_eq!(who(1), "Cid");
        assert_eq!(who(0), "Ann");
        assert_eq!(b.hunks[b.line_hunk[1]].subject, "shout two");
        assert!(blame(&repo, "nope.txt").is_err());

        // as of an older commit (Browse at a commit → History / Blame)
        let rename = log[1].oid;
        assert_eq!(
            file_log_from(&repo, "new.txt", Some(rename)).unwrap().len(),
            2
        );
        let b = blame_at(&repo, "new.txt", Some(rename)).unwrap();
        assert_eq!(b.lines[1], "two");
        assert_eq!(b.hunks[b.line_hunk[1]].author, "Ann");
        assert!(blame_at(&repo, "new.txt", Some(log[2].oid)).is_err());
    }
}
