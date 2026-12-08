//! Browse the repository as it was in a commit (commit menu / detail panel "Browse files",
//! branch and tag menus, Compare): a window with the commit's tree — folders read from libgit2
//! when opened, a path filter over every file (listed on a thread) — and a viewer for the picked
//! file: text with line numbers, Markdown rendered or as source, binary → size. Per file:
//! History / Blame as of that commit, Open, Save as…, Restore to the working copy.

use crate::compare::Job;
use crate::restore::{Out, Req};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, FontId, Rect, RichText, Sense};
use git2::{ObjectType, Oid, Repository};
use std::path::{Path, PathBuf};

const ROW: f32 = 22.0;
const LINE: f32 = 18.0;
/// Bigger files aren't shown (Save as… still works).
const MAX_VIEW: usize = 4 * 1024 * 1024;
/// Markdown is rendered up to this size (else shown as source).
const MAX_MD: usize = 300 * 1024;
/// Paths listed for the filter at most.
const MAX_ALL: usize = 500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Link,
    Submodule,
}

/// A tree entry (name = last path part).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub oid: Oid,
    pub kind: Kind,
}

fn kind_of(e: &git2::TreeEntry) -> Kind {
    match (e.kind(), e.filemode()) {
        (Some(ObjectType::Tree), _) => Kind::Dir,
        (Some(ObjectType::Commit), _) => Kind::Submodule,
        (_, 0o120000) => Kind::Link,
        _ => Kind::File,
    }
}

/// Entries of a tree, folders first, then by name (case-insensitive).
pub fn list_dir(repo: &Repository, tree: Oid, prefix: &str) -> Result<Vec<Entry>, String> {
    let t = repo.find_tree(tree).map_err(|e| e.message().to_string())?;
    let mut v: Vec<Entry> = t
        .iter()
        .map(|e| {
            let name = String::from_utf8_lossy(e.name_bytes()).to_string();
            Entry {
                path: if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                },
                name,
                oid: e.id(),
                kind: kind_of(&e),
            }
        })
        .collect();
    v.sort_by_key(|e| (e.kind != Kind::Dir, e.name.to_lowercase()));
    Ok(v)
}

/// Every file (not folder) of commit `rev`, in tree order; at most `cap` (`true` = more).
pub fn all_files(repo: &Repository, rev: Oid, cap: usize) -> Result<(Vec<Entry>, bool), String> {
    let tree = repo
        .find_commit(rev)
        .and_then(|c| c.tree())
        .map_err(|e| e.message().to_string())?;
    let mut out = Vec::new();
    let mut more = false;
    tree.walk(git2::TreeWalkMode::PreOrder, |dir, e| {
        let kind = kind_of(e);
        if kind == Kind::Dir {
            return git2::TreeWalkResult::Ok;
        }
        if out.len() >= cap {
            more = true;
            return git2::TreeWalkResult::Abort;
        }
        let name = String::from_utf8_lossy(e.name_bytes()).to_string();
        out.push(Entry {
            path: format!("{dir}{name}"),
            name,
            oid: e.id(),
            kind,
        });
        git2::TreeWalkResult::Ok
    })
    .or_else(|e| {
        if more {
            Ok(())
        } else {
            Err(e.message().to_string())
        }
    })?;
    Ok((out, more))
}

/// Indices of the entries whose path holds every word of `q` (case-insensitive).
pub fn filter(all: &[Entry], q: &str) -> Vec<usize> {
    let words: Vec<String> = q.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    all.iter()
        .enumerate()
        .filter(|(_, e)| {
            let p = e.path.to_lowercase();
            words.iter().all(|w| p.contains(w.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

pub fn is_markdown(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".md") || p.ends_with(".markdown") || p.ends_with(".mdx")
}

pub fn human_size(n: usize) -> String {
    match n {
        0..=1023 => format!("{n} bytes"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

enum Content {
    Text {
        lines: Vec<String>,
        text: String,
        /// Longest line in characters (tabs as 4), for the horizontal scroll.
        width: usize,
    },
    Binary,
    TooBig,
    Link(String),
    Submodule,
    Error(String),
}

struct FileView {
    entry: Entry,
    size: usize,
    content: Content,
    rendered: bool,
}

fn load_view(repo: &Repository, e: &Entry) -> FileView {
    let mut v = FileView {
        entry: e.clone(),
        size: 0,
        content: Content::Submodule,
        rendered: is_markdown(&e.path),
    };
    if e.kind == Kind::Submodule {
        return v;
    }
    // size first: a huge blob isn't read at all
    let size = repo
        .odb()
        .and_then(|o| o.read_header(e.oid))
        .map(|(n, _)| n)
        .unwrap_or(0);
    v.size = size;
    if size > MAX_VIEW {
        v.content = Content::TooBig;
        return v;
    }
    v.content = match repo.find_blob(e.oid) {
        Err(err) => Content::Error(err.message().to_string()),
        Ok(b) if e.kind == Kind::Link => {
            Content::Link(String::from_utf8_lossy(b.content()).to_string())
        }
        Ok(b) if b.is_binary() => Content::Binary,
        Ok(b) => {
            let text = String::from_utf8_lossy(b.content()).to_string();
            let lines: Vec<String> = text
                .lines()
                .map(|l| l.trim_end_matches('\r').replace('\t', "    "))
                .collect();
            let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            Content::Text { lines, text, width }
        }
    };
    v
}

struct Node {
    entry: Entry,
    depth: usize,
    /// Child node indices once the folder was read.
    children: Option<Vec<usize>>,
    open: bool,
}

pub struct Browser {
    pub repo: PathBuf,
    pub rev: Oid,
    git: Result<Repository, String>,
    title: String,
    detail: String,
    nodes: Vec<Node>,
    roots: Vec<usize>,
    /// Visible node indices (tree mode).
    rows: Vec<usize>,
    filter: String,
    all: Option<Job<(Vec<Entry>, bool)>>,
    hits: Option<(String, Vec<usize>)>,
    selected: Option<String>,
    view: Option<FileView>,
    scroll_to: Option<usize>,
    open: bool,
}

impl Browser {
    pub fn open(repo: &Path, rev: Oid) -> Self {
        let git = Repository::open(repo).map_err(|e| e.message().to_string());
        let (title, detail) = match &git {
            Ok(r) => match r.find_commit(rev) {
                Ok(c) => (
                    format!(
                        "{} at {}",
                        repo.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        &rev.to_string()[..7]
                    ),
                    format!(
                        "{} · {} · {}",
                        c.summary().ok().flatten().unwrap_or(""),
                        c.author().name().unwrap_or(""),
                        crate::filehist::ago(chrono::Utc::now().timestamp() - c.time().seconds())
                    ),
                ),
                Err(e) => (rev.to_string()[..7].to_string(), e.message().to_string()),
            },
            Err(_) => (rev.to_string()[..7].to_string(), String::new()),
        };
        let mut b = Self {
            repo: repo.to_path_buf(),
            rev,
            git,
            title,
            detail,
            nodes: Vec::new(),
            roots: Vec::new(),
            rows: Vec::new(),
            filter: String::new(),
            all: None,
            hits: None,
            selected: None,
            view: None,
            scroll_to: None,
            open: true,
        };
        let root = b
            .git
            .as_ref()
            .ok()
            .and_then(|r| r.find_commit(rev).ok())
            .map(|c| c.tree_id());
        if let Some(t) = root {
            b.roots = b.load_children(t, "", 0);
        }
        b.rebuild();
        b
    }

    fn load_children(&mut self, tree: Oid, prefix: &str, depth: usize) -> Vec<usize> {
        let Ok(repo) = &self.git else {
            return Vec::new();
        };
        let list = list_dir(repo, tree, prefix).unwrap_or_default();
        let mut ids = Vec::with_capacity(list.len());
        for entry in list {
            ids.push(self.nodes.len());
            self.nodes.push(Node {
                entry,
                depth,
                children: None,
                open: false,
            });
        }
        ids
    }

    fn toggle(&mut self, i: usize) {
        let n = &self.nodes[i];
        if n.entry.kind != Kind::Dir {
            return;
        }
        if n.children.is_none() {
            let (oid, path, depth) = (n.entry.oid, n.entry.path.clone(), n.depth + 1);
            let kids = self.load_children(oid, &path, depth);
            self.nodes[i].children = Some(kids);
        }
        self.nodes[i].open = !self.nodes[i].open;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        fn walk(nodes: &[Node], ids: &[usize], out: &mut Vec<usize>) {
            for &i in ids {
                out.push(i);
                if let (true, Some(k)) = (nodes[i].open, &nodes[i].children) {
                    walk(nodes, k, out);
                }
            }
        }
        let mut rows = Vec::new();
        walk(&self.nodes, &self.roots, &mut rows);
        self.rows = rows;
    }

    /// Open the folders down to `path` and select it.
    pub fn reveal(&mut self, path: &str) {
        let mut level = self.roots.clone();
        let parts: Vec<&str> = path.split('/').collect();
        for (k, part) in parts.iter().enumerate() {
            let Some(i) = level
                .iter()
                .copied()
                .find(|&i| self.nodes[i].entry.name == *part)
            else {
                return;
            };
            if k + 1 == parts.len() {
                self.select(i);
                self.scroll_to = self.rows.iter().position(|&r| r == i);
                return;
            }
            if !self.nodes[i].open {
                self.toggle(i);
            }
            level = self.nodes[i].children.clone().unwrap_or_default();
        }
    }

    fn select(&mut self, i: usize) {
        let e = self.nodes[i].entry.clone();
        if e.kind == Kind::Dir {
            self.toggle(i);
            return;
        }
        self.select_entry(&e);
    }

    fn select_entry(&mut self, e: &Entry) {
        self.selected = Some(e.path.clone());
        self.view = self.git.as_ref().ok().map(|r| load_view(r, e));
    }

    /// `false` when closed.
    pub fn ui(&mut self, ctx: &egui::Context, out: &mut Vec<Out>) -> bool {
        if let Some(j) = &mut self.all {
            j.poll();
        }
        let mut open = self.open;
        egui::Window::new(format!("Browse — {}", self.title))
            .id(egui::Id::unique(("browse", &self.repo, self.rev)))
            .open(&mut open)
            .default_size([1060.0, 680.0])
            .collapsible(false)
            .show(ctx, |ui| {
                let p = theme::pal(ui);
                if let Err(e) = &self.git {
                    ui.label(RichText::new(e).color(p.red));
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.rev.to_string()[..7])
                            .monospace()
                            .color(p.accent_hover),
                    );
                    ui.add(
                        egui::Label::new(RichText::new(&self.detail).color(p.subtext)).truncate(),
                    );
                });
                ui.add_space(4.0);
                self.tree_panel(ui, ctx, out);
                self.viewer(ui, out);
            });
        self.open = open;
        open
    }

    fn tree_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, out: &mut Vec<Out>) {
        let p = theme::pal(ui);
        let mut clicked: Option<usize> = None;
        let mut clicked_hit: Option<Entry> = None;
        let mut menu: Option<Out> = None;
        egui::Panel::left(egui::Id::unique(("browse_tree", &self.repo, self.rev)))
            .resizable(true)
            .default_size(320.0)
            .size_range(200.0..=640.0)
            .show(ui, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter by path…")
                        .desired_width(f32::INFINITY),
                );
                let q = self.filter.trim().to_string();
                if !q.is_empty() && self.all.is_none() {
                    let rev = self.rev;
                    self.all = Some(Job::spawn(&self.repo, ctx, move |r| {
                        all_files(r, rev, MAX_ALL)
                    }));
                }
                if r.changed() {
                    self.hits = None;
                }
                ui.add_space(4.0);
                if q.is_empty() {
                    self.tree_rows(ui, &mut clicked, &mut menu);
                    return;
                }
                // filter mode: matching files with their whole path
                let all = match self.all.as_ref().and_then(|j| j.ready()) {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(RichText::new("Listing files…").color(p.faint));
                        });
                        return;
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(p.red));
                        return;
                    }
                    Some(Ok((all, more))) => {
                        if *more {
                            ui.label(
                                RichText::new(format!(
                                    "Only the first {MAX_ALL} files are searched"
                                ))
                                .small()
                                .color(p.yellow),
                            );
                        }
                        all
                    }
                };
                if self.hits.as_ref().is_none_or(|(k, _)| *k != q) {
                    self.hits = Some((q.clone(), filter(all, &q)));
                }
                let hits = &self.hits.as_ref().expect("just set").1;
                ui.label(
                    RichText::new(format!(
                        "{} match{}",
                        hits.len(),
                        if hits.len() == 1 { "" } else { "es" }
                    ))
                    .small()
                    .color(p.subtext),
                );
                let selected = self.selected.clone();
                let repo = self.git.as_ref().ok();
                egui::ScrollArea::vertical()
                    .id_salt("browse_hits")
                    .auto_shrink(false)
                    .show_rows(ui, ROW, hits.len(), |ui, range| {
                        for i in range {
                            let e = &all[hits[i]];
                            let sel = selected.as_deref() == Some(e.path.as_str());
                            let resp = entry_row(ui, e, 0, None, sel, true);
                            if resp.clicked() {
                                clicked_hit = Some(e.clone());
                            }
                            resp.context_menu(|ui| {
                                if let Some(repo) = repo {
                                    menu = file_menu(ui, repo, &self.repo, self.rev, e);
                                }
                            });
                        }
                    });
            });
        if let Some(i) = clicked {
            self.select(i);
        }
        if let Some(e) = clicked_hit {
            self.select_entry(&e);
        }
        out.extend(menu);
    }

    fn tree_rows(
        &mut self,
        ui: &mut egui::Ui,
        clicked: &mut Option<usize>,
        menu: &mut Option<Out>,
    ) {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("browse_tree_rows")
            .auto_shrink(false);
        if let Some(r) = self.scroll_to.take() {
            scroll = scroll.vertical_scroll_offset((r as f32 * ROW - 120.0).max(0.0));
        }
        let selected = self.selected.clone();
        let repo = self.git.as_ref().ok();
        let (nodes, rows) = (&self.nodes, &self.rows);
        scroll.show_rows(ui, ROW, rows.len(), |ui, range| {
            for r in range {
                let i = rows[r];
                let n = &nodes[i];
                let sel = selected.as_deref() == Some(n.entry.path.as_str());
                let caret = (n.entry.kind == Kind::Dir).then_some(n.open);
                let resp = entry_row(ui, &n.entry, n.depth, caret, sel, false);
                if resp.clicked() {
                    *clicked = Some(i);
                }
                if n.entry.kind != Kind::Dir {
                    resp.context_menu(|ui| {
                        if let Some(repo) = repo {
                            *menu = file_menu(ui, repo, &self.repo, self.rev, &n.entry);
                        }
                    });
                }
            }
        });
    }

    fn viewer(&mut self, ui: &mut egui::Ui, out: &mut Vec<Out>) {
        let p = theme::pal(ui);
        let repo = self.git.as_ref().ok();
        let (repo_path, rev) = (self.repo.clone(), self.rev);
        egui::CentralPanel::default().show(ui, |ui| {
            let Some(v) = &mut self.view else {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Pick a file to see it as it was in this commit").color(p.faint));
                });
                return;
            };
            // header: path, size, actions
            let (dir, name) = match v.entry.path.rsplit_once('/') {
                Some((d, n)) => (format!("{d}/"), n.to_string()),
                None => (String::new(), v.entry.path.clone()),
            };
            egui::containers::Sides::new().shrink_left().truncate().show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(dir).monospace().color(p.faint));
                    ui.label(RichText::new(name).monospace().strong().color(p.text_strong))
                        .on_hover_text(&v.entry.path);
                    ui.add_space(10.0);
                    ui.label(RichText::new(human_size(v.size)).small().color(p.subtext));
                },
                |ui| {
                    let path = v.entry.path.clone();
                    let file = v.entry.kind != Kind::Submodule;
                    if let Some(repo) = repo {
                        if ui
                            .add_enabled(file, egui::Button::new("Restore to working copy"))
                            .on_hover_text(format!(
                                "git restore --source={} --worktree — the file becomes this version",
                                &rev.to_string()[..7]
                            ))
                            .clicked()
                        {
                            let req = crate::restore::restore_req(
                                repo,
                                rev,
                                rev.to_string()[..7].to_string(),
                                &path,
                            );
                            out.push(Out::File(repo_path.clone(), req));
                        }
                        if ui.add_enabled(file, egui::Button::new("Save as…")).clicked() {
                            if let Some(r) = crate::restore::save_as(repo, rev, &path) {
                                out.push(Out::File(repo_path.clone(), r));
                            }
                        }
                        if ui
                            .add_enabled(file, egui::Button::new("Open"))
                            .on_hover_text("A read-only copy in a temporary folder, in your editor")
                            .clicked()
                        {
                            let r = crate::restore::open_version(repo, rev, &path);
                            out.push(Out::File(repo_path.clone(), r));
                        }
                    }
                    ui.separator();
                    let text = matches!(v.content, Content::Text { .. });
                    if ui
                        .add_enabled(text, egui::Button::new("Blame"))
                        .on_hover_text("Who changed each line, as of this commit")
                        .clicked()
                    {
                        out.push(Out::History {
                            repo: repo_path.clone(),
                            path: path.clone(),
                            blame: true,
                            rev: Some(rev),
                        });
                    }
                    if ui
                        .button("History")
                        .on_hover_text("Every commit that changed this file, up to this one")
                        .clicked()
                    {
                        out.push(Out::History {
                            repo: repo_path.clone(),
                            path,
                            blame: false,
                            rev: Some(rev),
                        });
                    }
                },
            );
            let md = is_markdown(&v.entry.path) && v.size <= MAX_MD;
            if md && matches!(v.content, Content::Text { .. }) {
                let mut idx = usize::from(!v.rendered);
                if theme::segmented(ui, &["Rendered", "Source"], &mut idx) {
                    v.rendered = idx == 0;
                }
            }
            ui.separator();
            match &v.content {
                Content::Text { lines, text, width } => {
                    if md && v.rendered {
                        egui::ScrollArea::vertical()
                            .id_salt(("browse_md", &v.entry.path))
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                ui.set_max_width(860.0);
                                crate::markdown::show(ui, text);
                            });
                    } else {
                        text_rows(ui, lines, *width, &v.entry.path);
                    }
                }
                Content::Binary => note(ui, "Binary file — Save as… or Open to look at it"),
                Content::TooBig => note(
                    ui,
                    &format!("Too big to show here ({}) — Save as… or Open it", human_size(v.size)),
                ),
                Content::Link(t) => note(ui, &format!("Symbolic link → {t}")),
                Content::Submodule => note(
                    ui,
                    &format!("Submodule at commit {}", &v.entry.oid.to_string()[..7]),
                ),
                Content::Error(e) => {
                    ui.label(RichText::new(e).color(p.red));
                }
            }
        });
    }
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).color(theme::pal(ui).faint));
    });
}

/// File text with line numbers, virtualized.
fn text_rows(ui: &mut egui::Ui, lines: &[String], width: usize, path: &str) {
    let p = theme::pal(ui);
    let font = FontId::monospace(12.0);
    let char_w = ui
        .painter()
        .layout_no_wrap("M".into(), font.clone(), p.text)
        .size()
        .x;
    let digits = lines.len().max(1).to_string().len() as f32;
    let gutter = digits * char_w + 18.0;
    let content_w = gutter + (width as f32 + 2.0) * char_w;
    egui::ScrollArea::both()
        .id_salt(("browse_text", path))
        .auto_shrink(false)
        .show_rows(ui, LINE, lines.len(), |ui, range| {
            let w = content_w.max(ui.available_width());
            for i in range {
                let (rect, _) = ui.allocate_exact_size(vec2(w, LINE), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(
                    Rect::from_min_size(rect.min, vec2(gutter - 6.0, LINE)),
                    0.0,
                    p.stripe,
                );
                painter.text(
                    pos2(rect.left() + gutter - 12.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    (i + 1).to_string(),
                    FontId::monospace(11.0),
                    p.faint,
                );
                painter.text(
                    pos2(rect.left() + gutter, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &lines[i],
                    font.clone(),
                    p.text,
                );
            }
        });
}

/// A tree / filter row: caret (folders), icon, name (and folder in filter mode).
fn entry_row(
    ui: &mut egui::Ui,
    e: &Entry,
    depth: usize,
    caret: Option<bool>,
    selected: bool,
    full_path: bool,
) -> egui::Response {
    let p = theme::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 5.0, p.selection);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, p.hover);
    }
    let x = rect.left() + 6.0 + depth as f32 * 14.0;
    let cy = rect.center().y;
    if let Some(open) = caret {
        theme::paint_caret(&painter, pos2(x + 4.0, cy), open, p.subtext);
    }
    let (icon, ic) = match e.kind {
        Kind::Dir => ("🗀", p.blue),
        Kind::File => ("🗋", p.subtext),
        Kind::Link => ("↪", p.teal),
        Kind::Submodule => ("⊞", p.purple),
    };
    painter.text(
        pos2(x + 14.0, cy),
        egui::Align2::LEFT_CENTER,
        icon,
        FontId::proportional(13.0),
        ic,
    );
    let text_color = if selected { p.sel_text } else { p.text };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &e.name,
        0.0,
        egui::TextFormat::simple(FontId::proportional(13.0), text_color),
    );
    if full_path {
        if let Some((dir, _)) = e.path.rsplit_once('/') {
            job.append(
                &format!("  {dir}/"),
                0.0,
                egui::TextFormat::simple(FontId::proportional(12.0), p.faint),
            );
        }
    }
    let g = painter.layout_job(job);
    painter.galley(pos2(x + 34.0, cy - g.size().y / 2.0), g, text_color);
    resp.on_hover_text(&e.path)
}

/// Right-click menu of a file in Browse.
fn file_menu(
    ui: &mut egui::Ui,
    repo: &Repository,
    repo_path: &Path,
    rev: Oid,
    e: &Entry,
) -> Option<Out> {
    let mut out = None;
    let file = e.kind != Kind::Submodule;
    let short = rev.to_string()[..7].to_string();
    let r = |req: Req| Some(Out::File(repo_path.to_path_buf(), req));
    if ui
        .add_enabled(file, egui::Button::new("Restore to working copy"))
        .clicked()
    {
        out = r(crate::restore::restore_req(repo, rev, short, &e.path));
        ui.close();
    }
    if ui.add_enabled(file, egui::Button::new("Open")).clicked() {
        ui.close();
        out = r(crate::restore::open_version(repo, rev, &e.path));
    }
    if ui
        .add_enabled(file, egui::Button::new("Save as…"))
        .clicked()
    {
        ui.close();
        out = crate::restore::save_as(repo, rev, &e.path).and_then(r);
    }
    ui.separator();
    for (label, blame) in [("History", false), ("Blame", true)] {
        if ui.add_enabled(file, egui::Button::new(label)).clicked() {
            out = Some(Out::History {
                repo: repo_path.to_path_buf(),
                path: e.path.clone(),
                blame,
                rev: Some(rev),
            });
            ui.close();
        }
    }
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(e.path.clone());
        ui.close();
    }
    out
}

/// "Browse files" button for the commit detail panel.
pub fn button(ui: &mut egui::Ui, oid: Oid, actions: &mut Vec<crate::app::Action>) {
    if ui
        .small_button("Browse files")
        .on_hover_text("Every file as it was in this commit")
        .clicked()
    {
        actions.push(crate::app::Action::CompareBrowse(
            crate::compare::Open::Browse {
                rev: oid,
                path: None,
            },
        ));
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

    #[test]
    fn tree_listing_folders_first_and_filter() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::create_dir_all(d.join("src/ui")).unwrap();
        fs::create_dir_all(d.join("docs")).unwrap();
        fs::write(d.join("README.md"), "# Hi\n").unwrap();
        fs::write(d.join("b.txt"), "b\n").unwrap();
        fs::write(d.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(d.join("src/ui/view.rs"), "// view\n").unwrap();
        fs::write(d.join("docs/ไทย.md"), "สวัสดี\n").unwrap();
        fs::write(d.join("logo.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        let repo = Repository::open(d).unwrap();
        let c = repo.head().unwrap().peel_to_commit().unwrap();
        let root = list_dir(&repo, c.tree_id(), "").unwrap();
        let names: Vec<(&str, Kind)> = root.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(
            names,
            [
                ("docs", Kind::Dir),
                ("src", Kind::Dir),
                ("b.txt", Kind::File),
                ("logo.bin", Kind::File),
                ("README.md", Kind::File),
            ]
        );
        let src = list_dir(&repo, root[1].oid, "src").unwrap();
        assert_eq!(src[0].path, "src/ui");
        assert_eq!(src[1].path, "src/main.rs");

        let (all, more) = all_files(&repo, c.id(), 100).unwrap();
        assert!(!more);
        assert_eq!(all.len(), 6);
        assert!(all.iter().any(|e| e.path == "src/ui/view.rs"));
        let (few, more) = all_files(&repo, c.id(), 2).unwrap();
        assert!(more);
        assert_eq!(few.len(), 2);

        let hit = |q: &str| -> Vec<String> {
            filter(&all, q)
                .iter()
                .map(|&i| all[i].path.clone())
                .collect()
        };
        assert_eq!(hit("VIEW"), ["src/ui/view.rs"]);
        assert_eq!(hit("src rs").len(), 2);
        assert_eq!(hit("ไทย"), ["docs/ไทย.md"]);
        assert!(hit("   ").is_empty());

        let view = |path: &str| {
            let e = all.iter().find(|e| e.path == path).unwrap();
            load_view(&repo, e)
        };
        assert!(matches!(view("logo.bin").content, Content::Binary));
        match view("src/main.rs").content {
            Content::Text { lines, width, .. } => {
                assert_eq!(lines, ["fn main() {}"]);
                assert_eq!(width, 12);
            }
            _ => panic!("text expected"),
        }
        assert!(view("README.md").rendered);
        assert_eq!(view("README.md").size, 5);
    }

    #[test]
    fn sizes_and_markdown_names() {
        assert_eq!(human_size(12), "12 bytes");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(3 * 1_048_576), "3.0 MB");
        assert!(is_markdown("docs/README.MD"));
        assert!(!is_markdown("main.rs"));
    }
}
