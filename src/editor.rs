//! Editing a working-copy file inside FoxLayers: `EditState` = one file's buffer (UTF-8, ≤ 2 MB,
//! syntax colours via `highlight::TextHl`) with `editor` (line numbers + a code `TextEdit`, no
//! wrapping), save / revert and a check for changes on disk. Used by Code → Files (and a chat's
//! Files tab) and by the quick-edit window (`window`, ⌘S saves) opened from diffs and the palette.

use crate::app::RepoTab;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, RichText};
use std::path::PathBuf;
use std::time::SystemTime;

pub const MAX_SIZE: u64 = 2 * 1024 * 1024;

pub struct EditState {
    pub path: String,
    full: PathBuf,
    text: String,
    original: String,
    focus: bool,
    /// The ✕ was clicked once with unsaved edits.
    warned: bool,
    /// Syntax colours of the buffer (computed on a thread).
    hl: crate::highlight::TextHl,
    /// The file's modification time when read / saved, and when it was last looked at.
    mtime: Option<SystemTime>,
    checked: f64,
    /// Changed on disk while there are unsaved edits here.
    pub changed_on_disk: bool,
}

/// What `EditState::poll_disk` found.
#[derive(Debug, PartialEq, Eq)]
pub enum Disk {
    Same,
    /// Re-read (nothing was edited here).
    Reloaded,
    /// Changed on disk and edited here: `changed_on_disk` is set.
    Conflict,
    Gone,
}

impl EditState {
    pub fn open(workdir: &std::path::Path, path: &str) -> Result<EditState, String> {
        let full = workdir.join(path);
        let meta = std::fs::metadata(&full).map_err(|e| format!("Cannot open {path}: {e}"))?;
        if meta.len() > MAX_SIZE {
            return Err(format!(
                "{path} is too big to edit here — open it in your editor"
            ));
        }
        let bytes = std::fs::read(&full).map_err(|e| format!("Cannot read {path}: {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text"))?;
        Ok(Self::with_text(workdir, path, text, meta.modified().ok()))
    }

    /// A buffer for text already read (on a thread) with the file's modification time then.
    pub fn with_text(
        workdir: &std::path::Path,
        path: &str,
        text: String,
        mtime: Option<SystemTime>,
    ) -> EditState {
        EditState {
            path: path.into(),
            full: workdir.join(path),
            original: text.clone(),
            text,
            focus: true,
            warned: false,
            hl: crate::highlight::TextHl::new(path),
            mtime,
            checked: 0.0,
            changed_on_disk: false,
        }
    }

    /// Don't take the keyboard when shown (Code → Files: ↑ / ↓ keep browsing the tree until
    /// the text is clicked).
    pub fn unfocused(mut self) -> Self {
        self.focus = false;
        self
    }

    pub fn dirty(&self) -> bool {
        self.text != self.original
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Write the buffer (as is: the editor only ever saw what was on disk, line endings too).
    pub fn save(&mut self) -> Result<(), String> {
        std::fs::write(&self.full, &self.text)
            .map_err(|e| format!("Could not save {}: {e}", self.path))?;
        self.original = self.text.clone();
        self.mtime = std::fs::metadata(&self.full)
            .and_then(|m| m.modified())
            .ok();
        self.changed_on_disk = false;
        Ok(())
    }

    pub fn revert(&mut self) {
        self.text = self.original.clone();
    }

    /// Read the file again, dropping the edits here.
    pub fn reload(&mut self) -> Result<(), String> {
        let bytes =
            std::fs::read(&self.full).map_err(|e| format!("Cannot read {}: {e}", self.path))?;
        let text =
            String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", self.path))?;
        self.original = text.clone();
        self.text = text;
        self.mtime = std::fs::metadata(&self.full)
            .and_then(|m| m.modified())
            .ok();
        self.changed_on_disk = false;
        Ok(())
    }

    /// Keep the edits here; the file on disk will be overwritten by the next save.
    pub fn keep_mine(&mut self) {
        self.changed_on_disk = false;
        self.mtime = std::fs::metadata(&self.full)
            .and_then(|m| m.modified())
            .ok();
    }

    /// Look at the file on disk (at most every 1.5 s): changed by someone else (an agent, a
    /// checkout) → re-read when nothing is edited here, else flag `changed_on_disk`.
    pub fn poll_disk(&mut self, now: f64) -> Disk {
        if now - self.checked < 1.5 || self.changed_on_disk {
            return Disk::Same;
        }
        self.checked = now;
        let Ok(m) = std::fs::metadata(&self.full) else {
            return Disk::Gone;
        };
        let mtime = m.modified().ok();
        if mtime == self.mtime {
            return Disk::Same;
        }
        if self.dirty() {
            self.changed_on_disk = true;
            return Disk::Conflict;
        }
        if m.len() > MAX_SIZE || self.reload().is_err() {
            return Disk::Gone;
        }
        Disk::Reloaded
    }

    /// The editor filling the space left: line numbers that stay put, the code scrolling both
    /// ways (no wrapping, so a number is a line). `read_only`: shown, not editable.
    pub fn editor(&mut self, ui: &mut egui::Ui, read_only: bool) -> Option<egui::Response> {
        let p = pal(ui);
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let lines = self.text.split('\n').count().max(1);
        let digits = lines.to_string().len().max(2);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let gutter_w = digits as f32 * char_w + 18.0;
        let mut resp = None;
        let id = egui::Id::unique(("code_editor", &self.path));
        egui::ScrollArea::vertical()
            .id_salt(("code_editor_v", &self.path))
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // the numbers, on the editor's rows
                    let h = (lines as f32 * row_h + 8.0).max(ui.available_height());
                    let (g, _) = ui.allocate_exact_size(vec2(gutter_w, h), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(g, 0.0, p.mantle);
                    let clip = ui.clip_rect();
                    let first = ((clip.top() - g.top() - 4.0) / row_h).floor().max(0.0) as usize;
                    let last = (((clip.bottom() - g.top()) / row_h).ceil() as usize).min(lines);
                    for n in first..last {
                        painter.text(
                            egui::pos2(g.right() - 10.0, g.top() + 4.0 + n as f32 * row_h),
                            egui::Align2::RIGHT_TOP,
                            (n + 1).to_string(),
                            font.clone(),
                            p.faint,
                        );
                    }
                    egui::ScrollArea::horizontal()
                        .id_salt(("code_editor_h", &self.path))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let hl = &mut self.hl;
                            let mut layouter =
                                |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                                    hl.layout(ui, buf.as_str(), font, f32::INFINITY)
                                };
                            let r = ui.add(
                                egui::TextEdit::multiline(&mut self.text)
                                    .id(id)
                                    .code_editor()
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::symmetric(8, 4))
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(lines.max(20))
                                    .lock_focus(true)
                                    .interactive(!read_only)
                                    .layouter(&mut layouter),
                            );
                            resp = Some(r);
                        });
                });
            });
        if let Some(r) = &resp {
            if self.focus && !read_only {
                r.request_focus();
                self.focus = false;
            }
        }
        resp
    }

    /// Save on ⌘S (when there's something to save). Returns the toast.
    pub fn save_key(&mut self, ui: &egui::Ui) -> Option<(String, bool)> {
        if !self.dirty() {
            return None;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            return Some(match self.save() {
                Ok(()) => (format!("Saved {}", self.path), true),
                Err(e) => (e, false),
            });
        }
        None
    }

    /// The bar over the editor when the file changed on disk while edited here; returns a toast.
    pub fn disk_bar(&mut self, ui: &mut egui::Ui) -> Option<(String, bool)> {
        if !self.changed_on_disk {
            return None;
        }
        let p = pal(ui);
        let mut note = None;
        egui::Frame::new()
            .fill(theme::alpha(p.yellow, 0.12))
            .stroke(egui::Stroke::new(1.0, theme::alpha(p.yellow, 0.4)))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} changed on disk — and you have unsaved edits here.",
                            self.path
                        ))
                        .color(p.text),
                    );
                    if ui.button("Reload (drop my edits)").clicked() {
                        if let Err(e) = self.reload() {
                            note = Some((e, false));
                        }
                    }
                    if ui
                        .button("Keep mine")
                        .on_hover_text("Saving will overwrite the file on disk")
                        .clicked()
                    {
                        self.keep_mine();
                    }
                });
            });
        ui.add_space(4.0);
        note
    }
}

/// The edit window of the tab, if one is open. Returns a note for the toast.
pub fn window(ctx: &egui::Context, tab: &mut RepoTab) -> Option<(String, bool)> {
    let st = tab.edit.as_mut()?;
    let mut note = None;
    let mut open = true;
    let mut close = false;
    let mut saved = false;
    let title = format!("{}{}", if st.dirty() { "● " } else { "" }, st.path);
    egui::Window::new(title)
        .id(egui::Id::unique("quick_edit"))
        .open(&mut open)
        .default_size(vec2(760.0, 560.0))
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .min_size(vec2(360.0, 200.0))
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            let p = pal(ui);
            if let Some(n) = st.save_key(ui) {
                saved = n.1;
                note = Some(n);
            }
            ui.horizontal(|ui| {
                if theme::primary_button(
                    ui,
                    &format!("Save  ({})", theme::shortcut("S")),
                    st.dirty(),
                )
                .clicked()
                {
                    match st.save() {
                        Ok(()) => {
                            saved = true;
                            note = Some((format!("Saved {}", st.path), true));
                        }
                        Err(e) => note = Some((e, false)),
                    }
                }
                if ui
                    .add_enabled(st.dirty(), egui::Button::new("Revert"))
                    .clicked()
                {
                    st.revert();
                }
                if ui.button("Open in editor").clicked() {
                    if let Some(dir) = st.full.parent() {
                        if let Err(e) = crate::desktop::open_in_editor(dir, Some(&st.full), None) {
                            note = Some((e, false));
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let lines = st.text.lines().count();
                    ui.label(
                        RichText::new(format!("{lines} lines"))
                            .small()
                            .color(p.faint),
                    );
                });
            });
            ui.add_space(4.0);
            st.poll_disk(ui.input(|i| i.time));
            if let Some(n) = st.disk_bar(ui) {
                note = Some(n);
            }
            st.editor(ui, false);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !st.dirty() {
                close = true;
            }
        });
    if !open || close {
        match tab.edit.as_mut() {
            Some(st) if st.dirty() && !st.warned => {
                // first ✕ with unsaved edits: keep the window, warn once
                st.warned = true;
                note = Some(("Unsaved edits — close again to discard them".into(), false));
            }
            _ => tab.edit = None,
        }
    }
    if saved {
        tab.reload_fast();
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_revert_and_changes_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("a.rs"), "fn main() {}\r\n// ไทย\n").unwrap();
        let mut st = EditState::open(d, "a.rs").unwrap();
        assert!(!st.dirty());
        st.text.push_str("// more\n");
        assert!(st.dirty());
        st.revert();
        assert!(!st.dirty());
        st.text.push_str("// saved\n");
        st.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("a.rs")).unwrap(),
            "fn main() {}\r\n// ไทย\n// saved\n",
            "line endings kept as they were"
        );
        // changed by someone else while nothing is edited here: re-read
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join("a.rs"), "changed\n").unwrap();
        bump_mtime(&d.join("a.rs"));
        assert_eq!(st.poll_disk(10.0), Disk::Reloaded);
        assert_eq!(st.text(), "changed\n");
        // … and while edited here: flagged, nothing lost
        st.text.push_str("mine\n");
        std::fs::write(d.join("a.rs"), "theirs\n").unwrap();
        bump_mtime(&d.join("a.rs"));
        assert_eq!(st.poll_disk(20.0), Disk::Conflict);
        assert!(st.changed_on_disk);
        assert_eq!(st.text(), "changed\nmine\n");
        st.keep_mine();
        assert!(!st.changed_on_disk && st.dirty());
        // not text / too big: not opened
        std::fs::write(d.join("b.bin"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(EditState::open(d, "b.bin").is_err());
        std::fs::remove_file(d.join("a.rs")).unwrap();
        assert_eq!(st.poll_disk(30.0), Disk::Gone);
    }

    /// A modification time surely different from the last one (coarse file systems).
    fn bump_mtime(p: &std::path::Path) {
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
    }
}
