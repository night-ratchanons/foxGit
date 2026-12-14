//! Files tab of an agent chat and Code → Files (like an editor's file explorer): the files of
//! the copy as a tree (tracked + untracked, `.gitignore` respected), a filter box, and the picked
//! file — text files in an editor (`editor::EditState`: line numbers, syntax colours, ⌘S;
//! read-only while the agent works; Markdown has Preview | Edit), others previewed (preview.rs)
//! — with Open in editor, Reveal and Mention in prompt (`@path` into the chat box). Another file
//! picked over unsaved edits asks Save / Discard first. The list is read on a thread with
//! `git ls-files -z -co --exclude-standard` when the tab opens, when the agent finishes a turn,
//! and on ↻.

use crate::filetree::{self, Row, ROW_H};
use crate::preview::{self, Content};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, FontId, Rect, RichText, Sense};
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// What the chat has to do for the tab.
pub enum FilesAction {
    /// Put `@path` into the message box (and show the Chat tab).
    Mention(String),
    Notify(String),
    /// A file was saved (the toast's text).
    Saved(String),
    /// A page: show it live in the chat's Preview tab.
    Preview(String),
}

/// A file read for the Files tab: its preview, and its text for the editor when it's UTF-8 text
/// small enough to edit (with its modification time then).
type Loaded = (
    String,
    Content,
    Option<(String, Option<std::time::SystemTime>)>,
);

#[derive(Default)]
pub struct Files {
    list: Option<Arc<Vec<String>>>,
    loading: Option<Receiver<Result<Vec<String>, String>>>,
    error: Option<String>,
    /// Read the list again next time the tab shows.
    stale: bool,
    filter: String,
    collapsed: HashSet<String>,
    selected: Option<String>,
    /// The picked file's preview (path, content) — kept while a newer one loads.
    preview: Option<(String, Arc<Content>)>,
    preview_rx: Option<Receiver<Loaded>>,
    /// The picked file in the editor (text files), its folder, and Markdown shown rendered.
    edit: Option<crate::editor::EditState>,
    edit_dir: Option<std::path::PathBuf>,
    md_preview: bool,
    /// A file picked while the open one has unsaved edits (Save / Discard / Cancel first).
    pending: Option<String>,
    /// A page / SVG / PDF shown as its source instead of rendered.
    source: bool,
    /// Pages offer Live preview (the chat's Preview tab) — set by the chat's inspector.
    pub live_tab: bool,
    was_running: bool,
    #[cfg(debug_assertions)]
    demo_done: bool,
}

/// Paths of the working copy: tracked and untracked, ignored ones left out (NUL-separated
/// output, so names with spaces, quotes or Thai come through exactly).
pub fn list_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut c = std::process::Command::new("git");
    c.args(["ls-files", "-z", "-co", "--exclude-standard"])
        .current_dir(dir)
        .stdin(std::process::Stdio::null());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    let out = c.output().map_err(|e| format!("Could not run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_ls_files(&out.stdout))
}

/// `git ls-files -z` output → sorted, de-duplicated paths (conflicted files come once per
/// stage).
pub fn parse_ls_files(out: &[u8]) -> Vec<String> {
    let mut v: Vec<String> = out
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Paths matching the filter (case-insensitive, every word somewhere in the path).
pub fn filtered<'a>(paths: &'a [String], filter: &str) -> Vec<&'a str> {
    let words: Vec<String> = filter
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .collect();
    paths
        .iter()
        .filter(|p| {
            let l = p.to_lowercase();
            words.iter().all(|w| l.contains(w.as_str()))
        })
        .map(|p| p.as_str())
        .collect()
}

impl Files {
    /// Read the list again when the tab shows next.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    fn reload(&mut self, dir: &Path, ctx: &egui::Context) {
        self.stale = false;
        let (tx, rx) = channel();
        let (dir2, ctx2) = (dir.to_path_buf(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(list_files(&dir2));
            ctx2.request_repaint();
        });
        self.loading = Some(rx);
        // the open file may have changed too
        if let Some(p) = self.selected.clone() {
            self.load_preview(dir, &p, ctx);
        }
    }

    fn select(&mut self, dir: &Path, path: &str, ctx: &egui::Context) {
        // unsaved edits in the open file: ask first
        if self
            .edit
            .as_ref()
            .is_some_and(|e| e.dirty() && e.path != path)
        {
            self.pending = Some(path.to_string());
            return;
        }
        self.pending = None;
        if self.selected.as_deref() != Some(path) {
            self.edit = None;
            self.md_preview = true;
        }
        self.selected = Some(path.to_string());
        self.load_preview(dir, path, ctx);
    }

    /// Pick `path` and show its preview (a file chip clicked in the chat), opening its folders.
    pub fn show_file(&mut self, dir: &Path, path: &str, ctx: &egui::Context) {
        let mut acc = String::new();
        for part in path
            .split('/')
            .collect::<Vec<_>>()
            .iter()
            .rev()
            .skip(1)
            .rev()
        {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.collapsed.remove(&acc);
        }
        self.select(dir, path, ctx);
    }

    fn load_preview(&mut self, dir: &Path, path: &str, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (abs, rel, ctx) = (dir.join(path), path.to_string(), ctx.clone());
        self.edit_dir = Some(dir.to_path_buf());
        std::thread::spawn(move || {
            let c = preview::file(&abs, &rel);
            // text the editor can take: UTF-8, not too big
            let text = matches!(c, Content::Text(_) | Content::Markdown(_))
                .then(|| std::fs::metadata(&abs).ok())
                .flatten()
                .filter(|m| m.len() <= crate::editor::MAX_SIZE)
                .and_then(|m| {
                    let b = std::fs::read(&abs).ok()?;
                    let t = String::from_utf8(b).ok()?;
                    Some((t, m.modified().ok()))
                });
            let _ = tx.send((rel, c, text));
            ctx.request_repaint();
        });
        self.preview_rx = Some(rx);
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.loading {
            if let Ok(res) = rx.try_recv() {
                self.loading = None;
                match res {
                    Ok(list) => {
                        self.list = Some(Arc::new(list));
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some(rx) = &self.preview_rx {
            if let Ok((path, c, text)) = rx.try_recv() {
                self.preview_rx = None;
                // unsaved edits of this file stay (its changes on disk are looked at by the editor)
                let keep = self
                    .edit
                    .as_ref()
                    .is_some_and(|e| e.path == path && e.dirty());
                if !keep {
                    self.edit = match (text, &self.edit_dir) {
                        (Some((t, mtime)), Some(dir)) => Some(
                            crate::editor::EditState::with_text(dir, &path, t, mtime).unfocused(),
                        ),
                        _ => None,
                    };
                }
                self.preview = Some((path, Arc::new(c)));
            }
        }
    }

    /// The tab. `ready` = the agent's copy exists; `running` = the agent is working.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        dir: &Path,
        ready: bool,
        running: bool,
    ) -> Option<FilesAction> {
        let ctx = ui.ctx().clone();
        if !ready {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "No files yet — the agent's copy is made with the first message.",
                    )
                    .weak(),
                );
            });
            return None;
        }
        // a turn just ended: the agent may have added / removed files
        if self.was_running && !running {
            self.stale = true;
        }
        self.was_running = running;
        if (self.list.is_none() || self.stale) && self.loading.is_none() {
            self.reload(dir, &ctx);
        }
        self.poll();
        #[cfg(debug_assertions)]
        self.demo(dir, &ctx);

        let mut out = None;
        // narrow (the chat's inspector): the tree above the preview
        let stacked = ui.available_width() < 640.0;
        let tree = if stacked {
            let h = ui.available_height();
            egui::Panel::top(egui::Id::unique(("agent_files_tree_top", dir)))
                .resizable(true)
                .default_size((h * 0.45).max(120.0))
                .size_range(100.0..=(h - 80.0).max(120.0))
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 6,
                }))
        } else {
            egui::Panel::left(egui::Id::unique(("agent_files_tree", dir)))
                .resizable(true)
                .default_size(300.0)
                .size_range(200.0..=600.0)
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: 8,
                    top: 0,
                    bottom: 0,
                }))
        };
        tree.show(ui, |ui| {
            // fill the panel (else it shrinks to a spinner while the list loads, and stays so)
            ui.set_min_height(ui.available_height());
            if let Some(a) = self.tree(ui, dir, &ctx) {
                out = Some(a);
            }
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: if stacked { 0 } else { 10 },
                right: 0,
                top: if stacked { 6 } else { 0 },
                bottom: 0,
            }))
            .show(ui, |ui| {
                if let Some(a) = self.preview_pane(ui, dir, running) {
                    out = Some(a);
                }
            });
        out
    }

    fn tree(&mut self, ui: &mut egui::Ui, dir: &Path, ctx: &egui::Context) -> Option<FilesAction> {
        let p = pal(ui);
        let mut out = None;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 24.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let busy = self.loading.is_some();
                if ui
                    .add_enabled(!busy, egui::Button::new("↻"))
                    .on_hover_text("Read the file list again")
                    .clicked()
                {
                    self.reload(dir, ctx);
                }
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter files…")
                        .desired_width(ui.available_width()),
                );
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.filter.clear();
                }
            },
        );
        ui.add_space(4.0);
        if let Some(e) = &self.error {
            ui.colored_label(p.red, e);
        }
        let Some(list) = self.list.clone() else {
            if self.loading.is_some() {
                ui.add(egui::Spinner::new().size(16.0));
            }
            return None;
        };
        let shown = filtered(&list, &self.filter);
        let filtering = !self.filter.trim().is_empty();
        let none = HashSet::new();
        // a filter shows every match (folders open)
        let rows = filetree::rows(
            shown.iter().copied(),
            if filtering { &none } else { &self.collapsed },
        );
        ui.label(
            RichText::new(if filtering {
                format!("{} of {} files", shown.len(), list.len())
            } else {
                format!("{} files", list.len())
            })
            .small()
            .color(p.faint),
        );
        // ↑ / ↓ through the visible files when nothing else has the keyboard
        let files: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                Row::File { index, .. } => Some(shown[*index]),
                _ => None,
            })
            .collect();
        let mut scroll_to = None;
        if ui.memory(|m| m.focused().is_none()) {
            let (up, down) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                )
            });
            if up || down {
                let cur = self
                    .selected
                    .as_deref()
                    .and_then(|s| files.iter().position(|f| *f == s));
                let next = match cur {
                    Some(c) if up => c.checked_sub(1),
                    Some(c) => (c + 1 < files.len()).then_some(c + 1),
                    None => (!files.is_empty()).then_some(0),
                };
                if let Some(n) = next {
                    let path = files[n].to_string();
                    scroll_to = rows.iter().position(
                        |r| matches!(r, Row::File { index, .. } if shown[*index] == path),
                    );
                    self.select(dir, &path, ctx);
                }
            }
        }
        if rows.is_empty() {
            ui.label(RichText::new("No files match").weak());
            return None;
        }
        let mut toggle: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt(("agent_files_rows", dir))
            .auto_shrink(false)
            .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                if let Some(r) = scroll_to {
                    let top = ui.min_rect().top() + (r as f32 - range.start as f32) * ROW_H;
                    ui.scroll_to_rect(
                        Rect::from_min_size(pos2(ui.min_rect().left(), top), vec2(width, ROW_H)),
                        None,
                    );
                }
                for row in &rows[range] {
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
                    match row {
                        Row::Folder {
                            path,
                            label,
                            depth,
                            files,
                            open,
                        } => {
                            paint_row(
                                ui,
                                rect,
                                &resp,
                                false,
                                *depth,
                                Some(*open),
                                label,
                                Some(*files),
                            );
                            if resp.clicked() && !filtering {
                                toggle = Some(path.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Reveal in file manager").clicked() {
                                    crate::tabs::reveal_in_file_manager(&dir.join(path));
                                    ui.close();
                                }
                                if ui.button("Mention in prompt").clicked() {
                                    out = Some(FilesAction::Mention(format!("{path}/")));
                                    ui.close();
                                }
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(format!("{path}/"));
                                    ui.close();
                                }
                            });
                        }
                        Row::File { index, depth } => {
                            let path = shown[*index];
                            let name = path.rsplit('/').next().unwrap_or(path);
                            let sel = self.selected.as_deref() == Some(path);
                            paint_row(ui, rect, &resp, sel, *depth, None, name, None);
                            let resp = resp.on_hover_text(path);
                            if resp.double_clicked() {
                                if let Err(e) =
                                    crate::desktop::open_in_editor(dir, Some(&dir.join(path)), None)
                                {
                                    out = Some(FilesAction::Notify(e));
                                }
                            } else if resp.clicked() && !sel {
                                self.select(dir, path, ctx);
                            }
                            resp.context_menu(|ui| {
                                if let Some(a) = file_actions(ui, dir, path, true) {
                                    out = Some(a);
                                }
                            });
                        }
                    }
                }
            });
        if let Some(t) = toggle {
            if !self.collapsed.remove(&t) {
                self.collapsed.insert(t);
            }
        }
        out
    }

    fn preview_pane(
        &mut self,
        ui: &mut egui::Ui,
        dir: &Path,
        running: bool,
    ) -> Option<FilesAction> {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let Some(path) = self.selected.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Pick a file to see it — double-click opens it in your editor")
                        .weak(),
                );
            });
            return None;
        };
        let mut out = None;
        let toast = |n: (String, bool)| {
            if n.1 {
                FilesAction::Saved(n.0)
            } else {
                FilesAction::Notify(n.0)
            }
        };
        let is_md = matches!(&self.preview, Some((pp, c)) if *pp == path && matches!(**c, Content::Markdown(_)));
        // the editor for this file (not while another one loads)
        let editing = self.edit.as_ref().is_some_and(|e| e.path == path);
        if editing {
            let now = ui.input(|i| i.time);
            if let Some(st) = self.edit.as_mut() {
                if st.poll_disk(now) == crate::editor::Disk::Reloaded && is_md {
                    self.preview = Some((
                        path.clone(),
                        Arc::new(Content::Markdown(st.text().to_string())),
                    ));
                }
                if !running {
                    if let Some(n) = st.save_key(ui) {
                        out = Some(toast(n));
                    }
                }
            }
        }
        let dirty = editing && self.edit.as_ref().is_some_and(|e| e.dirty());
        egui::containers::Sides::new()
            .shrink_left()
            .truncate()
            .show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (d, n) = match path.rsplit_once('/') {
                        Some((d, n)) => (format!("{d}/"), n.to_string()),
                        None => (String::new(), path.clone()),
                    };
                    if dirty {
                        ui.label(RichText::new("● ").color(p.yellow))
                            .on_hover_text("Unsaved edits");
                    }
                    ui.label(RichText::new(d).monospace().color(p.faint));
                    ui.label(RichText::new(n).monospace().strong().color(p.text_strong))
                        .on_hover_text(&path);
                },
                |ui| {
                    ui.horizontal(|ui| {
                        if let Some(a) = file_actions(ui, dir, &path, false) {
                            out = Some(a);
                        }
                    });
                },
            );
        // what this kind of file offers: Rendered | Source, Preview | Edit, Save / Revert, browser
        let offers = editing
            || crate::quicklook::renders(&path)
            || crate::quicklook::is_page(&path)
            || preview::is_live_page(&path);
        if offers {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                // a page: live, in the chat's Preview tab
                if self.live_tab
                    && preview::is_live_page(&path)
                    && crate::look::button(
                        ui,
                        "play",
                        "Live preview",
                        crate::look::Kind::Primary,
                        true,
                        true,
                    )
                    .on_hover_text(
                        "The page in the Preview tab — links and scripts work, and it reloads by itself when its files change",
                    )
                    .clicked()
                {
                    out = Some(FilesAction::Preview(path.clone()));
                }
                // a page: in the browser (scripts and links work there; served live, so it
                // reloads by itself there too)
                if crate::quicklook::is_page(&path)
                    && ui
                        .button("Open in browser")
                        .on_hover_text("The page in your browser — scripts and links work there, and it reloads by itself when its files change")
                        .clicked()
                {
                    let url = crate::liveserve::url_for(dir, &path).unwrap_or_else(|_| {
                        format!("file://{}", dir.join(&path).display())
                    });
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                // a page / SVG / PDF: as rendered, or its source
                if crate::quicklook::renders(&path) {
                    ui.add_space(6.0);
                    let mut k = usize::from(self.source);
                    if crate::look::seg(
                        ui,
                        egui::Id::unique(("files_rendered", &path)),
                        &["Rendered", "Source"],
                        &mut k,
                    ) {
                        self.source = k == 1;
                    }
                }
                if editing && (self.source || !crate::quicklook::renders(&path)) {
                    ui.add_space(6.0);
                    if is_md {
                        let mut k = usize::from(!self.md_preview);
                        if crate::look::seg(
                            ui,
                            egui::Id::unique(("files_md_mode", &path)),
                            &["Preview", "Edit"],
                            &mut k,
                        ) {
                            self.md_preview = k == 0;
                            if let (true, Some(st)) = (self.md_preview, &self.edit) {
                                self.preview = Some((
                                    path.clone(),
                                    Arc::new(Content::Markdown(st.text().to_string())),
                                ));
                            }
                        }
                    }
                    if let Some(st) = self.edit.as_mut() {
                        if dirty
                            && crate::look::button(
                                ui,
                                "",
                                "Revert",
                                crate::look::Kind::Secondary,
                                true,
                                true,
                            )
                            .on_hover_text("Drop the edits — back to the file on disk")
                            .clicked()
                        {
                            st.revert();
                        }
                        let save = format!("Save  {}", theme::shortcut("S"));
                        if crate::look::button(
                            ui,
                            "",
                            &save,
                            crate::look::Kind::Primary,
                            true,
                            dirty && !running,
                        )
                        .on_disabled_hover_text(if running {
                            "The agent is working in this copy — wait for it"
                        } else {
                            "Nothing to save"
                        })
                        .clicked()
                        {
                            out = Some(toast(match st.save() {
                                Ok(()) => (format!("Saved {}", st.path), true),
                                Err(e) => (e, false),
                            }));
                        }
                    }
                }
            });
        }
        ui.separator();
        // another file was picked over unsaved edits
        if let Some(next) = self.pending.clone() {
            let mut go = false;
            egui::Frame::new()
                .fill(theme::alpha(p.yellow, 0.12))
                .stroke(egui::Stroke::new(1.0, theme::alpha(p.yellow, 0.4)))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Unsaved edits in {path} — save them before opening {next}?"
                            ))
                            .color(p.text),
                        );
                        if let Some(st) = self.edit.as_mut() {
                            if ui
                                .add_enabled(!running, egui::Button::new("Save"))
                                .clicked()
                            {
                                match st.save() {
                                    Ok(()) => {
                                        out =
                                            Some(FilesAction::Saved(format!("Saved {}", st.path)));
                                        go = true;
                                    }
                                    Err(e) => out = Some(FilesAction::Notify(e)),
                                }
                            }
                            if ui.button("Discard").clicked() {
                                st.revert();
                                go = true;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.pending = None;
                        }
                    });
                });
            ui.add_space(4.0);
            if go {
                self.select(dir, &next, &ctx);
                return out;
            }
        }
        // a page / SVG / PDF as it looks (Quick Look; edits re-render once saved)
        if crate::quicklook::renders(&path) && !self.source {
            preview::rendered(ui, &dir.join(&path));
            return out;
        }
        if editing {
            if let Some(st) = self.edit.as_mut() {
                if let Some(n) = st.disk_bar(ui) {
                    out = Some(toast(n));
                }
            }
        }
        if editing && !(is_md && self.md_preview) {
            if running {
                ui.label(
                    RichText::new("Read only while the agent works in this copy")
                        .small()
                        .color(p.faint),
                );
            }
            if let Some(st) = self.edit.as_mut() {
                st.editor(ui, running);
            }
            return out;
        }
        match &self.preview {
            Some((p, c)) if *p == path => preview::show(ui, c, ("agent_file", &path)),
            _ => {
                ui.add(egui::Spinner::new().size(16.0));
            }
        }
        out
    }

    /// Dev only: `FOXGIT_DEMO=…,agentfile:<path>` opens that file in the Files tab.
    #[cfg(debug_assertions)]
    fn demo(&mut self, dir: &Path, ctx: &egui::Context) {
        if self.demo_done {
            return;
        }
        self.demo_done = true;
        let Ok(v) = std::env::var("FOXGIT_DEMO") else {
            return;
        };
        for part in v.split(',') {
            if let Some(p) = part.strip_prefix("agentfile:") {
                self.select(dir, p, ctx);
            }
            if let Some(f) = part.strip_prefix("agentfilter:") {
                self.filter = f.to_string();
            }
        }
    }
}

/// Open in editor · Reveal · Mention in prompt (+ Copy path in the context menu).
fn file_actions(ui: &mut egui::Ui, dir: &Path, path: &str, menu: bool) -> Option<FilesAction> {
    let mut out = None;
    let abs = dir.join(path);
    let editor = crate::desktop::editor()
        .map(|(n, _)| format!("Open in {n}"))
        .unwrap_or_else(|| "Open in editor".into());
    // right-to-left in the header: the last one shows first
    let items: [(&str, u8); 3] = if menu {
        [
            (editor.as_str(), 0),
            ("Reveal in file manager", 1),
            ("Mention in prompt", 2),
        ]
    } else {
        [
            ("@ Mention in prompt", 2),
            ("Reveal", 1),
            (editor.as_str(), 0),
        ]
    };
    for (label, what) in items {
        let b = if menu {
            ui.button(label)
        } else {
            ui.button(label).on_hover_text(match what {
                0 => "Open this file in your code editor",
                1 => "Show it in the file manager",
                _ => "Put @path into the message box so the agent reads it",
            })
        };
        if b.clicked() {
            match what {
                0 => {
                    if let Err(e) = crate::desktop::open_in_editor(dir, Some(&abs), None) {
                        out = Some(FilesAction::Notify(e));
                    }
                }
                1 => crate::tabs::reveal_in_file_manager(&abs),
                _ => out = Some(FilesAction::Mention(path.to_string())),
            }
            if menu {
                ui.close();
            }
        }
    }
    if menu && ui.button("Copy path").clicked() {
        ui.ctx().copy_text(path.to_string());
        ui.close();
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    selected: bool,
    depth: usize,
    folder: Option<bool>,
    label: &str,
    count: Option<usize>,
) {
    let p = pal(ui);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 5.0, p.selection);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, p.hover);
    }
    let cy = rect.center().y;
    let x = rect.left() + 6.0 + depth as f32 * 14.0;
    let mut right = rect.right() - 6.0;
    if let Some(n) = count {
        let t = n.to_string();
        let w = theme::pill_width(painter, &t);
        theme::paint_pill(painter, right - w, cy, &t, p.surface1, p.subtext);
        right -= w + 6.0;
    }
    let text_x = match folder {
        Some(open) => {
            theme::paint_caret(painter, pos2(x + 4.0, cy), open, p.faint);
            painter.text(
                pos2(x + 20.0, cy),
                egui::Align2::CENTER_CENTER,
                if open { "🗁" } else { "🗀" },
                FontId::proportional(12.5),
                p.yellow,
            );
            x + 31.0
        }
        None => x + 14.0,
    };
    let color = if selected { p.sel_text } else { p.text };
    let g = painter.layout_no_wrap(label.to_string(), FontId::proportional(13.0), color);
    let clip = Rect::from_min_max(
        pos2(text_x, rect.top()),
        pos2(right.max(text_x), rect.bottom()),
    )
    .intersect(ui.clip_rect());
    let gh = g.size().y;
    painter
        .with_clip_rect(clip)
        .galley(pos2(text_x, cy - gh / 2.0), g, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nul_separated_paths() {
        let out = b"b.txt\0a dir/\xe0\xb9\x84\xe0\xb8\x97\xe0\xb8\xa2.md\0b.txt\0say \"hi\".txt\0";
        assert_eq!(
            parse_ls_files(out),
            ["a dir/ไทย.md", "b.txt", "say \"hi\".txt"]
        );
        assert!(parse_ls_files(b"").is_empty());
    }

    #[test]
    fn filter_matches_every_word() {
        let paths: Vec<String> = ["src/app/settings.rs", "src/main.rs", "docs/Settings.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            filtered(&paths, ""),
            paths.iter().map(|s| s.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(
            filtered(&paths, "settings"),
            ["src/app/settings.rs", "docs/Settings.md"]
        );
        assert_eq!(filtered(&paths, "src set"), ["src/app/settings.rs"]);
        assert!(filtered(&paths, "nothing").is_empty());
    }

    #[test]
    fn lists_tracked_and_untracked_but_not_ignored() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let git = |args: &[&str]| {
            let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert!(crate::git::run_git(d, &a, None).ok, "{args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(d.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(d.join("tracked.txt"), "x").unwrap();
        git(&["add", "."]);
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/big.bin"), "x").unwrap();
        std::fs::create_dir_all(d.join("new dir")).unwrap();
        std::fs::write(d.join("new dir/ใหม่.txt"), "x").unwrap();
        assert_eq!(
            list_files(d).unwrap(),
            [".gitignore", "new dir/ใหม่.txt", "tracked.txt"]
        );
    }
}
