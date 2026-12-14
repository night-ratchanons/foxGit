//! The Changes tab of an agent chat (in its inspector): everything the agent changed in its copy
//! compared with the branch it started from (commits + uncommitted + new files), file by file,
//! with syntax colours. Select lines, write a comment, collect a few, and send them to the agent
//! as one review message. The diff is read on a thread (the inspector shows it all the time);
//! narrow, the file list sits above the diff and marks the file the agent is editing right now.

use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense};
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub struct FileStat {
    pub path: String,
    /// A, M, D, R, T or ? (new, untracked).
    pub status: char,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub path: String,
    /// New-side (or old-side for removed lines) line numbers.
    pub lines: (u32, u32),
    pub quote: String,
    pub text: String,
}

/// Where the agent's branch left the base: merge-base of HEAD and `base`.
fn base_tree<'r>(repo: &'r git2::Repository, base: &str) -> Result<git2::Tree<'r>, String> {
    let head = repo
        .head()
        .ok()
        .and_then(|h| h.target())
        .ok_or("the agent's copy has no commits")?;
    let b = repo
        .revparse_single(base)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| format!("can't find {base}: {}", e.message()))?
        .id();
    let mb = repo.merge_base(head, b).unwrap_or(b);
    repo.find_commit(mb)
        .and_then(|c| c.tree())
        .map_err(|e| e.message().to_string())
}

fn diff<'r>(
    repo: &'r git2::Repository,
    base: &str,
    path: Option<&str>,
) -> Result<git2::Diff<'r>, String> {
    let tree = base_tree(repo, base)?;
    let mut o = git2::DiffOptions::new();
    o.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .include_typechange(true)
        .context_lines(3);
    if let Some(p) = path {
        o.pathspec(p).disable_pathspec_match(true);
    }
    let mut d = repo
        .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut o))
        .map_err(|e| e.message().to_string())?;
    let mut f = git2::DiffFindOptions::new();
    f.renames(true);
    let _ = d.find_similar(Some(&mut f));
    Ok(d)
}

/// Every file the agent touched.
pub fn list(worktree: &Path, base: &str) -> Result<Vec<FileStat>, String> {
    let repo = git2::Repository::open(worktree).map_err(|e| e.message().to_string())?;
    let d = diff(&repo, base, None)?;
    let mut out = Vec::new();
    for (i, delta) in d.deltas().enumerate() {
        let path = delta
            .new_file()
            .path()
            .or(delta.old_file().path())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let status = match delta.status() {
            git2::Delta::Added => 'A',
            git2::Delta::Deleted => 'D',
            git2::Delta::Renamed => 'R',
            git2::Delta::Typechange => 'T',
            git2::Delta::Untracked => '?',
            _ => 'M',
        };
        let (added, removed) = git2::Patch::from_diff(&d, i)
            .ok()
            .flatten()
            .and_then(|p| p.line_stats().ok())
            .map(|(_, a, r)| (a, r))
            .unwrap_or((0, 0));
        out.push(FileStat {
            path,
            status,
            added,
            removed,
        });
    }
    Ok(out)
}

/// Diff rows of one file. `Ok(None)` for binary files.
pub fn rows(worktree: &Path, base: &str, path: &str) -> Result<Option<Vec<Row>>, String> {
    let repo = git2::Repository::open(worktree).map_err(|e| e.message().to_string())?;
    let d = diff(&repo, base, Some(path))?;
    let Some(patch) = git2::Patch::from_diff(&d, 0).map_err(|e| e.message().to_string())? else {
        return Ok(Some(Vec::new()));
    };
    if patch.delta().flags().is_binary() {
        return Ok(None);
    }
    let mut out = Vec::new();
    for h in 0..patch.num_hunks() {
        let (hunk, n) = patch.hunk(h).map_err(|e| e.message().to_string())?;
        out.push(Row {
            kind: Kind::Hunk,
            old: None,
            new: None,
            text: String::from_utf8_lossy(hunk.header())
                .trim_end()
                .to_string(),
        });
        for l in 0..n {
            let line = patch
                .line_in_hunk(h, l)
                .map_err(|e| e.message().to_string())?;
            let kind = match line.origin() {
                '+' => Kind::Added,
                '-' => Kind::Removed,
                ' ' => Kind::Context,
                _ => continue, // "\ No newline at end of file"
            };
            out.push(Row {
                kind,
                old: line.old_lineno(),
                new: line.new_lineno(),
                text: String::from_utf8_lossy(line.content())
                    .trim_end_matches(['\n', '\r'])
                    .to_string(),
            });
        }
    }
    Ok(Some(out))
}

/// One message with every comment, quoting the lines they're about.
pub fn review_message(comments: &[Comment]) -> String {
    let mut s = String::from("Review comments on your changes — please address each one:\n");
    for (i, c) in comments.iter().enumerate() {
        let where_ = if c.lines.0 == c.lines.1 {
            format!("line {}", c.lines.0)
        } else {
            format!("lines {}–{}", c.lines.0, c.lines.1)
        };
        s.push_str(&format!(
            "\n{}. `{}` {where_}:\n```\n{}\n```\n{}\n",
            i + 1,
            c.path,
            c.quote.trim_end(),
            c.text.trim()
        ));
    }
    s
}

/// One file's diff rows (`None` = binary), or why they couldn't be read.
type RowsRead = Result<Option<Vec<Row>>, String>;

/// A background read: the file list (when asked) and one file's rows (+ their syntax colours).
struct Loaded {
    files: Option<Result<Vec<FileStat>, String>>,
    rows: Option<(String, RowsRead, Vec<crate::highlight::LineSpans>)>,
}

/// Syntax colours of a file's diff rows (the text as drawn: tabs as four spaces; hunk headers
/// left out). Blocking — runs with the read, on its thread.
fn row_syntax(path: &str, rows: &RowsRead) -> Vec<crate::highlight::LineSpans> {
    match rows {
        Ok(Some(r)) => {
            let texts: Vec<String> = r
                .iter()
                .map(|x| match x.kind {
                    Kind::Hunk => String::new(),
                    _ => x.text.replace('\t', "    "),
                })
                .collect();
            crate::highlight::text_lines(path, &texts)
        }
        _ => Vec::new(),
    }
}

/// A row's text as a layout job with its syntax colours.
fn colored(
    text: String,
    spans: &[crate::highlight::Span],
    font: &FontId,
    plain: Color32,
    dark: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let fmt = |c: Color32| egui::TextFormat::simple(font.clone(), c);
    let mut pos = 0usize;
    for sp in spans {
        let (a, b) = (sp.start as usize, (sp.end as usize).min(text.len()));
        if a < pos || a >= b || !text.is_char_boundary(a) || !text.is_char_boundary(b) {
            continue;
        }
        if a > pos {
            job.append(&text[pos..a], 0.0, fmt(plain));
        }
        job.append(
            &text[a..b],
            0.0,
            fmt(crate::highlight::tok_color(sp.tok, dark, plain)),
        );
        pos = b;
    }
    if pos < text.len() {
        job.append(&text[pos..], 0.0, fmt(plain));
    }
    job
}

#[derive(Default)]
pub struct Review {
    files: Option<Result<Vec<FileStat>, String>>,
    loaded: Option<Instant>,
    /// Read the list again (what's shown stays until the new one is there).
    stale: bool,
    selected: Option<String>,
    rows: Option<RowsRead>,
    /// The file `rows` belong to.
    rows_for: Option<String>,
    /// Syntax colours of `rows` (empty: plain).
    syntax: Vec<crate::highlight::LineSpans>,
    /// A read running on a thread (libgit2 diffs stay off the UI thread).
    job: Option<std::sync::mpsc::Receiver<Loaded>>,
    sel: Option<(usize, usize)>,
    anchor: Option<usize>,
    dragging: bool,
    comment: String,
    pub pending: Vec<Comment>,
}

pub enum ReviewAction {
    /// Send this message to the agent.
    Send(String),
    Open(String, Option<u32>),
    /// Put this into the message box (the picked lines — Add to chat / ⌘L).
    Quote(String),
}

/// The picked lines of a file's diff as a message snippet: where, then the lines.
pub fn quote_lines(path: &str, rows: &[Row]) -> String {
    let nums: Vec<u32> = rows.iter().filter_map(|r| r.new.or(r.old)).collect();
    let (lo, hi) = (
        nums.iter().min().copied().unwrap_or(0),
        nums.iter().max().copied().unwrap_or(0),
    );
    let where_ = if lo == hi {
        format!("line {lo}")
    } else {
        format!("lines {lo}–{hi}")
    };
    let body: Vec<String> = rows
        .iter()
        .filter(|r| r.kind != Kind::Hunk)
        .map(|r| {
            let m = match r.kind {
                Kind::Added => "+",
                Kind::Removed => "-",
                _ => " ",
            };
            format!("{m}{}", r.text)
        })
        .collect();
    format!(
        "In `{path}` ({where_}):\n```diff\n{}\n```\n",
        body.join("\n")
    )
}

impl Review {
    /// The lines picked in the open file's diff, as a message snippet (⌘L).
    pub fn selection_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        let path = self.selected.as_ref()?;
        let rows = match self.shown_rows() {
            Some(Ok(Some(r))) => r,
            _ => return None,
        };
        rows.get(a..=b).map(|r| quote_lines(path, r))
    }

    pub fn clear_selection(&mut self) {
        self.sel = None;
    }

    /// Re-read the file list (and the open file) soon; what's shown stays meanwhile.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Read the file list if it isn't read (the chat's activity chips show its +/−).
    pub fn ensure(&mut self, ctx: &egui::Context, worktree: &Path, base: &str) {
        if self.files.is_none() || self.job.is_some() {
            self.load(ctx, worktree, base);
        }
    }

    fn list_ok(&self) -> Option<&Vec<FileStat>> {
        self.files.as_ref().and_then(|f| f.as_ref().ok())
    }

    /// Lines added / removed in `path`, if it's in the (loaded) list.
    pub fn stat(&self, path: &str) -> Option<(usize, usize)> {
        self.list_ok()?
            .iter()
            .find(|f| f.path == path)
            .map(|f| (f.added, f.removed))
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.list_ok()
            .is_some_and(|f| f.iter().any(|x| x.path == path))
    }

    /// How many files changed (once loaded).
    pub fn count(&self) -> Option<usize> {
        self.list_ok().map(|f| f.len())
    }

    /// Show `path`'s diff.
    pub fn select(&mut self, path: &str) {
        if self.selected.as_deref() != Some(path) {
            self.selected = Some(path.to_string());
            self.sel = None;
            self.anchor = None;
        }
    }

    /// The rows of the picked file, once read.
    fn shown_rows(&self) -> Option<&RowsRead> {
        (self.rows_for.is_some() && self.rows_for == self.selected)
            .then_some(self.rows.as_ref())
            .flatten()
    }

    /// Take a finished read; start the next one that's needed.
    fn load(&mut self, ctx: &egui::Context, worktree: &Path, base: &str) {
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Ok(l) => {
                    self.job = None;
                    if let Some(files) = l.files {
                        if let Ok(f) = &files {
                            if self
                                .selected
                                .as_ref()
                                .is_none_or(|s| !f.iter().any(|x| &x.path == s))
                            {
                                self.selected = f.first().map(|x| x.path.clone());
                                self.sel = None;
                            }
                        }
                        self.files = Some(files);
                        self.loaded = Some(Instant::now());
                    }
                    if let Some((path, rows, syntax)) = l.rows {
                        self.rows = Some(rows);
                        self.rows_for = Some(path);
                        self.syntax = syntax;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.job = None,
            }
        }
        let want_files = self.files.is_none() || self.stale;
        let want_rows = self.selected.is_some() && (self.rows_for != self.selected || want_files);
        if !want_files && !want_rows {
            return;
        }
        self.stale = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let (wt, base, ctx) = (worktree.to_path_buf(), base.to_string(), ctx.clone());
        let selected = self.selected.clone();
        std::thread::spawn(move || {
            let files = want_files.then(|| list(&wt, &base));
            // the picked file, or the first one when it's gone from the list
            let path = match (&files, selected) {
                (Some(Ok(f)), Some(s)) if f.iter().any(|x| x.path == s) => Some(s),
                (Some(Ok(f)), _) => f.first().map(|x| x.path.clone()),
                (_, s) => s,
            };
            let rows = path.map(|p| {
                let r = rows(&wt, &base, &p);
                let syntax = row_syntax(&p, &r);
                (p, r, syntax)
            });
            let _ = tx.send(Loaded { files, rows });
            ctx.request_repaint();
        });
        self.job = Some(rx);
    }

    /// The tab. `editing` = the file the agent is editing right now (marked in the list).
    /// Narrower than 640 pt (a chat's inspector) the list goes above the diff.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        worktree: &Path,
        base: &str,
        ready: bool,
        busy: bool,
        editing: Option<&str>,
    ) -> Vec<ReviewAction> {
        let mut out = Vec::new();
        let p = pal(ui);
        let stacked = ui.available_width() < 640.0;
        if !ready {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "No changes yet — the agent's copy is made with the first message.",
                    )
                    .weak(),
                );
            });
            return out;
        }
        // live while the agent works
        if busy
            && self
                .loaded
                .is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(3))
        {
            self.invalidate();
        }
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(3));
        }
        self.load(ui.ctx(), worktree, base);
        let files = match &self.files {
            Some(Ok(f)) => f.clone(),
            Some(Err(e)) => {
                ui.add_space(8.0);
                ui.label(RichText::new(e).color(p.red));
                return out;
            }
            None => {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(16.0)));
                return out;
            }
        };
        if stacked {
            self.stacked(ui, &files, editing, busy, &mut out);
            return out;
        }
        // ---- top bar
        ui.horizontal(|ui| {
            let (a, r) = files
                .iter()
                .fold((0, 0), |(a, r), x| (a + x.added, r + x.removed));
            ui.label(
                RichText::new(format!("{} file(s) changed since {base}", files.len()))
                    .color(p.subtext),
            );
            ui.label(RichText::new(format!("+{a}")).monospace().color(p.green));
            ui.label(RichText::new(format!("−{r}")).monospace().color(p.red));
            if ui.small_button("⟳").on_hover_text("Reload").clicked() {
                self.invalidate();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.send_button(ui, busy, &mut out);
            });
        });
        ui.add_space(4.0);
        if files.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("No changes yet").weak());
            });
            return out;
        }

        // ---- file list
        egui::Panel::left("agent_review_files")
            .resizable(true)
            .default_size(260.0)
            .size_range(160.0..=(ui.available_width() * 0.5).clamp(160.0, 520.0))
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("agent_review_list")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for f in &files {
                            self.file_row(ui, f, editing, 26.0);
                        }
                    });
            });
        if self.header(ui, false, busy, &mut out) {
            self.diff(ui, false, &mut out);
        }
        out
    }

    /// "Send n comment(s) to the agent" (+ Clear), when there are comments.
    fn send_button(&mut self, ui: &mut egui::Ui, busy: bool, out: &mut Vec<ReviewAction>) {
        if self.pending.is_empty() {
            return;
        }
        let label = format!("Send {} comment(s) to the agent", self.pending.len());
        if theme::primary_button(ui, &label, true)
            .on_hover_text(if busy {
                "Queued until the agent finishes this step"
            } else {
                "One message with every comment"
            })
            .clicked()
        {
            out.push(ReviewAction::Send(review_message(&self.pending)));
            self.pending.clear();
        }
        if ui.small_button("Clear").clicked() {
            self.pending.clear();
        }
    }

    /// The inspector layout: the files on top (scrolling past 40 % of the height), the diff of
    /// the picked one under them.
    fn stacked(
        &mut self,
        ui: &mut egui::Ui,
        files: &[FileStat],
        editing: Option<&str>,
        busy: bool,
        out: &mut Vec<ReviewAction>,
    ) {
        let p = pal(ui);
        if files.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("No changes yet").weak());
            });
            return;
        }
        let row_h = 25.0;
        let list_h = (files.len() as f32 * (row_h + 2.0) + 12.0)
            .min((ui.available_height() * 0.4).max(row_h * 2.0 + 12.0));
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("agent_review_list_stacked")
                    .max_height(list_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for f in files {
                            self.file_row(ui, f, editing, row_h);
                        }
                    });
            });
        let r = ui.separator();
        let _ = r;
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                if self.header(ui, true, busy, out) {
                    self.diff(ui, true, out);
                }
            });
        let _ = p;
    }

    /// One file of the list; a click shows its diff.
    fn file_row(&mut self, ui: &mut egui::Ui, f: &FileStat, editing: Option<&str>, h: f32) {
        let p = pal(ui);
        let sel = self.selected.as_deref() == Some(f.path.as_str());
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        let painter = ui.painter();
        if sel {
            painter.rect_filled(rect, 6.0, if p.dark { p.surface1 } else { p.selection });
        } else if resp.hovered() {
            painter.rect_filled(rect, 6.0, p.hover);
        }
        let c = match f.status {
            'A' | '?' => p.green,
            'D' => p.red,
            'R' => p.blue,
            _ => p.yellow,
        };
        let letter = if f.status == '?' { 'A' } else { f.status };
        painter.text(
            pos2(rect.left() + 10.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            letter,
            FontId::monospace(11.0),
            c,
        );
        // +a −r on the right
        let ag = painter.layout_no_wrap(format!("+{}", f.added), FontId::monospace(11.0), p.green);
        let rg = painter.layout_no_wrap(format!("−{}", f.removed), FontId::monospace(11.0), p.red);
        let show_r = f.removed > 0;
        let sw = ag.size().x + if show_r { rg.size().x + 6.0 } else { 0.0 };
        let mut x = rect.right() - sw - 8.0;
        let ay = rect.center().y - ag.size().y / 2.0;
        let aw = ag.size().x;
        painter.galley(pos2(x, ay), ag, p.green);
        x += aw + 6.0;
        if show_r {
            painter.galley(pos2(x, ay), rg, p.red);
        }
        let (dir, name) = match f.path.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), f.path.clone()),
        };
        let clip = egui::Rect::from_min_max(
            pos2(rect.left() + 20.0, rect.top()),
            pos2(rect.right() - sw - 14.0, rect.bottom()),
        );
        let tp = painter.with_clip_rect(clip.intersect(ui.clip_rect()));
        let ng = tp.layout_no_wrap(
            name,
            FontId::proportional(12.5),
            if sel && !p.dark {
                p.sel_text
            } else {
                p.text_strong
            },
        );
        let nw = ng.size().x;
        tp.galley(
            pos2(rect.left() + 22.0, rect.center().y - ng.size().y / 2.0),
            ng,
            p.text,
        );
        let dg = tp.layout_no_wrap(dir, FontId::proportional(11.0), p.faint);
        let dw = dg.size().x;
        tp.galley(
            pos2(rect.left() + 28.0 + nw, rect.center().y - dg.size().y / 2.0),
            dg,
            p.faint,
        );
        if editing == Some(f.path.as_str()) {
            let x = rect.left() + 34.0 + nw + dw;
            tp.circle_filled(pos2(x + 3.0, rect.center().y), 3.0, p.accent_hover);
            tp.text(
                pos2(x + 9.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "editing",
                FontId::proportional(11.5),
                p.accent_hover,
            );
        }
        let n = self.pending.iter().filter(|c| c.path == f.path).count();
        if n > 0 {
            painter.circle_filled(pos2(rect.left() + 3.0, rect.center().y), 3.0, p.accent);
        }
        if resp.on_hover_text(&f.path).clicked() && !sel {
            self.select(&f.path);
        }
    }

    /// The picked file's path + ↗, and the comment bar. False when there's no diff to draw.
    fn header(
        &mut self,
        ui: &mut egui::Ui,
        compact: bool,
        busy: bool,
        out: &mut Vec<ReviewAction>,
    ) -> bool {
        let p = pal(ui);
        let Some(path) = self.selected.clone() else {
            return false;
        };
        let rows = match self.shown_rows() {
            Some(Ok(Some(r))) => r.clone(),
            Some(Ok(None)) => {
                ui.label(RichText::new("Binary file").weak());
                return false;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(p.red));
                return false;
            }
            None => return false,
        };
        ui.horizontal(|ui| {
            let text = RichText::new(&path).monospace().color(if compact {
                p.subtext
            } else {
                p.text_strong
            });
            let text = if compact {
                text.size(11.5)
            } else {
                text.strong()
            };
            ui.add(egui::Label::new(text).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if compact {
                    self.send_button(ui, busy, out);
                    if self.pending.is_empty() {
                        ui.label(
                            RichText::new("drag lines to comment")
                                .size(11.0)
                                .color(p.faint),
                        );
                    }
                }
                let open = if compact {
                    ui.link(RichText::new("↗ editor").size(11.5))
                } else {
                    ui.small_button("↗")
                };
                if open.on_hover_text("Open in your editor").clicked() {
                    let line = self
                        .sel
                        .and_then(|(a, _)| rows.get(a))
                        .and_then(|r| r.new.or(r.old));
                    out.push(ReviewAction::Open(path.clone(), line));
                }
            });
        });
        if compact && self.sel.is_none() {
            return true;
        }
        let bar_h = 34.0;
        ui.allocate_ui(vec2(ui.available_width(), bar_h), |ui| {
            ui.horizontal(|ui| match self.sel {
                None => {
                    ui.label(
                        RichText::new("Click or drag over lines to comment on them")
                            .small()
                            .color(p.faint),
                    );
                }
                Some((a, b)) => {
                    let nums: Vec<u32> =
                        rows[a..=b].iter().filter_map(|r| r.new.or(r.old)).collect();
                    let (lo, hi) = (
                        nums.iter().min().copied().unwrap_or(0),
                        nums.iter().max().copied().unwrap_or(0),
                    );
                    ui.label(
                        RichText::new(if lo == hi {
                            format!("Line {lo}")
                        } else {
                            format!("Lines {lo}–{hi}")
                        })
                        .color(p.accent_hover),
                    );
                    let w = (ui.available_width() - 190.0).max(110.0);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.comment)
                            .hint_text("Comment for the agent…")
                            .desired_width(w),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ok = !self.comment.trim().is_empty();
                    let make = |text: &str| Comment {
                        path: path.clone(),
                        lines: (lo, hi),
                        quote: rows[a..=b]
                            .iter()
                            .filter(|r| r.kind != Kind::Hunk)
                            .map(|r| {
                                let m = match r.kind {
                                    Kind::Added => "+",
                                    Kind::Removed => "-",
                                    _ => " ",
                                };
                                format!("{m}{}", r.text)
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                        text: text.to_string(),
                    };
                    if ui
                        .add_enabled(ok, egui::Button::new("Add"))
                        .on_hover_text("Collect it; send all at once")
                        .clicked()
                        || (enter && ok)
                    {
                        self.pending.push(make(&self.comment));
                        self.comment.clear();
                        self.sel = None;
                    }
                    if ui
                        .add_enabled(ok, egui::Button::new("Ask now"))
                        .on_hover_text("Send just this comment")
                        .clicked()
                    {
                        out.push(ReviewAction::Send(review_message(&[make(&self.comment)])));
                        self.comment.clear();
                        self.sel = None;
                    }
                    if ui
                        .small_button(format!("Add to chat {}", crate::theme::shortcut("L")))
                        .on_hover_text("Put these lines into the message box")
                        .clicked()
                    {
                        out.push(ReviewAction::Quote(quote_lines(&path, &rows[a..=b])));
                        self.sel = None;
                    }
                    if ui.small_button("×").clicked() {
                        self.sel = None;
                    }
                }
            });
        });
        true
    }

    /// The diff rows (select lines by click / drag / shift-click).
    fn diff(&mut self, ui: &mut egui::Ui, compact: bool, _out: &mut Vec<ReviewAction>) {
        let p = pal(ui);
        let Some(path) = self.selected.clone() else {
            return;
        };
        let rows = match self.shown_rows() {
            Some(Ok(Some(r))) => r.clone(),
            _ => return,
        };
        let font = FontId::monospace(if compact { 11.5 } else { 12.5 });
        let num_font = FontId::monospace(if compact { 10.5 } else { 11.0 });
        // columns: old no. · new no. · mark · text
        let (c_old, c_new, c_mark, c_text) = if compact {
            (30.0, 62.0, 68.0, 80.0)
        } else {
            (44.0, 82.0, 90.0, 104.0)
        };
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + if compact { 2.0 } else { 3.0 };
        let commented: Vec<(u32, u32)> = self
            .pending
            .iter()
            .filter(|c| c.path == path)
            .map(|c| c.lines)
            .collect();
        let (mut clicked, mut hovered_row) = (None, None);
        egui::ScrollArea::both()
            .id_salt("agent_review_diff")
            .auto_shrink(false)
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                for i in range {
                    let r = &rows[i];
                    let text = r.text.replace('\t', "    ");
                    let g = match self.syntax.get(i).and_then(|s| s.as_deref()) {
                        Some(spans) if r.kind != Kind::Hunk => ui
                            .painter()
                            .layout_job(colored(text, spans, &font, p.text, p.dark)),
                        _ => ui.painter().layout_no_wrap(
                            text,
                            font.clone(),
                            if r.kind == Kind::Hunk { p.blue } else { p.text },
                        ),
                    };
                    let w = (g.size().x + c_text + 6.0).max(ui.available_width());
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(w, row_h), Sense::click_and_drag());
                    let in_sel = self.sel.is_some_and(|(a, b)| i >= a && i <= b);
                    let painter = ui.painter();
                    let bg = match r.kind {
                        Kind::Added => theme::alpha(p.green, 0.13),
                        Kind::Removed => theme::alpha(p.red, 0.13),
                        Kind::Hunk => theme::alpha(p.blue, 0.10),
                        Kind::Context => Color32::TRANSPARENT,
                    };
                    painter.rect_filled(rect, 0.0, bg);
                    if in_sel {
                        painter.rect_filled(rect, 0.0, theme::alpha(p.accent, 0.25));
                        painter.rect_filled(
                            egui::Rect::from_min_size(rect.left_top(), vec2(3.0, row_h)),
                            0.0,
                            p.accent,
                        );
                    } else if resp.hovered() && r.kind != Kind::Hunk {
                        painter.rect_filled(rect, 0.0, theme::alpha(p.accent, 0.08));
                    }
                    let n = r.new.or(r.old);
                    if n.is_some_and(|n| commented.iter().any(|(a, b)| n >= *a && n <= *b)) {
                        painter.circle_filled(
                            pos2(rect.left() + 5.0, rect.center().y),
                            3.0,
                            p.accent,
                        );
                    }
                    if let Some(o) = r.old {
                        painter.text(
                            pos2(rect.left() + c_old, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            o.to_string(),
                            num_font.clone(),
                            p.faint,
                        );
                    }
                    if let Some(nn) = r.new {
                        painter.text(
                            pos2(rect.left() + c_new, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            nn.to_string(),
                            num_font.clone(),
                            p.faint,
                        );
                    }
                    let (mark, fg) = match r.kind {
                        Kind::Added => ("+", p.green),
                        Kind::Removed => ("−", p.red),
                        Kind::Hunk => ("", p.blue),
                        Kind::Context => ("", p.text),
                    };
                    painter.text(
                        pos2(rect.left() + c_mark, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        mark,
                        font.clone(),
                        fg,
                    );
                    let color = if r.kind == Kind::Hunk { p.blue } else { p.text };
                    painter.galley(pos2(rect.left() + c_text, rect.top() + 1.5), g, color);
                    if r.kind != Kind::Hunk {
                        if resp.drag_started() || resp.clicked() {
                            clicked = Some((i, ui.input(|x| x.modifiers.shift)));
                        }
                        if resp.contains_pointer() {
                            hovered_row = Some(i);
                        }
                    }
                }
            });
        let down = ui.input(|i| i.pointer.primary_down());
        if let Some((i, shift)) = clicked {
            match (shift, self.anchor) {
                (true, Some(a)) => self.sel = Some((a.min(i), a.max(i))),
                _ => {
                    self.anchor = Some(i);
                    self.sel = Some((i, i));
                }
            }
            self.dragging = true;
        } else if self.dragging && down {
            if let (Some(a), Some(h)) = (self.anchor, hovered_row) {
                self.sel = Some((a.min(h), a.max(h)));
            }
        }
        if !down {
            self.dragging = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn git(d: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn lists_commits_uncommitted_and_new_files_since_the_base() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(d.join("gone.txt"), "bye\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "base"]);
        git(d, &["checkout", "-q", "-b", "agent/x"]);
        fs::write(d.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        git(d, &["commit", "-q", "-am", "agent commit"]);
        fs::remove_file(d.join("gone.txt")).unwrap();
        fs::write(d.join("ใหม่ file.txt"), "new\n").unwrap();
        // the base moving on doesn't show up as the agent's change
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("base-only.txt"), "x\n").unwrap();
        git(d, &["add", "base-only.txt"]);
        git(d, &["commit", "-q", "-m", "base moves"]);
        git(d, &["checkout", "-q", "agent/x"]);

        let files = list(d, "main").unwrap();
        let mut got: Vec<(String, char, usize, usize)> = files
            .iter()
            .map(|f| (f.path.clone(), f.status, f.added, f.removed))
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                ("a.txt".to_string(), 'M', 1, 1),
                ("gone.txt".to_string(), 'D', 0, 1),
                ("ใหม่ file.txt".to_string(), '?', 1, 0),
            ]
        );
        let r = rows(d, "main", "a.txt").unwrap().unwrap();
        assert_eq!(r[0].kind, Kind::Hunk);
        let changed: Vec<(Kind, Option<u32>, Option<u32>, &str)> = r
            .iter()
            .filter(|x| x.kind != Kind::Context && x.kind != Kind::Hunk)
            .map(|x| (x.kind, x.old, x.new, x.text.as_str()))
            .collect();
        assert_eq!(
            changed,
            [
                (Kind::Removed, Some(2), None, "two"),
                (Kind::Added, None, Some(2), "TWO")
            ]
        );
        let r = rows(d, "main", "ใหม่ file.txt").unwrap().unwrap();
        assert_eq!(r.last().unwrap().text, "new");
    }

    #[test]
    fn review_message_quotes_each_comment() {
        let m = review_message(&[
            Comment {
                path: "src/a.rs".into(),
                lines: (3, 3),
                quote: "+let x = 1;".into(),
                text: "Use a constant".into(),
            },
            Comment {
                path: "b.rs".into(),
                lines: (1, 4),
                quote: " a\n-b".into(),
                text: " Why? ".into(),
            },
        ]);
        assert!(m.contains("1. `src/a.rs` line 3:\n```\n+let x = 1;\n```\nUse a constant"));
        assert!(m.contains("2. `b.rs` lines 1–4:"));
        assert!(m.contains("\nWhy?\n"));
    }
}
