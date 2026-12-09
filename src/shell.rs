//! Pieces of the window around every page: the jump bar (⌘K) of the title bar, chips, the
//! notification bell's popup, spinners / progress bars / chat status dots, plus the
//! notification log and the file list the jump bar searches. The project rail and menu are
//! `crate::nav`.
//!
//! Like the views, these draw from plain data and return what was clicked; `app/chrome.rs`
//! builds the data from the app's state and applies the result.

pub mod model;

use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// ⌘N on macOS (Ctrl+Shift+N elsewhere: Ctrl+N belongs to the shell in the terminal).
pub fn new_workspace_key(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| {
        if cfg!(target_os = "macos") {
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::N)
        } else {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::N,
            )
        }
    })
}

/// Label of the New workspace shortcut.
pub fn new_workspace_shortcut() -> String {
    if cfg!(target_os = "macos") {
        theme::shortcut("N")
    } else {
        theme::shortcut("Shift+N")
    }
}

/// Label of the jump bar / palette shortcut.
pub fn jump_shortcut() -> String {
    theme::shortcut(if cfg!(target_os = "macos") {
        "K"
    } else {
        "Shift+P"
    })
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// A line of the notification log (the bell).
#[derive(Clone, Debug)]
pub struct Note {
    pub at: i64,
    pub text: String,
    pub ok: bool,
}

/// Files of a project for the jump bar (`git ls-files` on a thread).
#[derive(Default)]
struct FileList {
    at: Option<Instant>,
    rx: Option<Receiver<Vec<String>>>,
    list: Vec<String>,
}

#[derive(Default)]
pub struct ShellState {
    /// Toasts so far, newest last.
    pub notes: VecDeque<Note>,
    /// Problems since the bell was last opened.
    pub unread: usize,
    logo: Option<egui::TextureHandle>,
    files: HashMap<PathBuf, FileList>,
    /// Files arrived for this project since the last call of [`ShellState::take_files`].
    fresh: Vec<PathBuf>,
}

const MAX_NOTES: usize = 60;
/// The jump bar lists at most this many files of a project.
pub const MAX_FILES: usize = 20_000;

impl ShellState {
    /// Keep a toast in the log.
    pub fn log(&mut self, text: &str, ok: bool) {
        if self.notes.back().is_some_and(|n| n.text == text) {
            return;
        }
        self.notes.push_back(Note {
            at: chrono::Utc::now().timestamp(),
            text: text.to_string(),
            ok,
        });
        while self.notes.len() > MAX_NOTES {
            self.notes.pop_front();
        }
        if !ok {
            self.unread += 1;
        }
    }

    /// The small logo for the top bar (loaded once).
    pub fn logo(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.logo.is_none() {
            if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
                "../assets/icon/foxlayers-256.png"
            )) {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                );
                self.logo = Some(ctx.load_texture("foxgit_logo_small", img, Default::default()));
            }
        }
        self.logo.as_ref().map(|t| t.id())
    }

    /// Read the files of `repo` again when they're older than a minute.
    pub fn want_files(&mut self, repo: &Path, ctx: &egui::Context) {
        let f = self.files.entry(repo.to_path_buf()).or_default();
        let stale = f.at.is_none_or(|t| t.elapsed() > Duration::from_secs(60));
        if !stale || f.rx.is_some() {
            return;
        }
        f.at = Some(Instant::now());
        let (tx, rx) = channel();
        f.rx = Some(rx);
        let (dir, ctx) = (repo.to_path_buf(), ctx.clone());
        std::thread::spawn(move || {
            let mut list = crate::agents::overview::list_files(&dir).unwrap_or_default();
            list.truncate(MAX_FILES);
            let _ = tx.send(list);
            ctx.request_repaint();
        });
    }

    /// Read the files of `repo` once (the first time it's the current project), so the jump
    /// bar has them when it opens.
    pub fn prewarm(&mut self, repo: &Path, ctx: &egui::Context) {
        if !self.files.contains_key(repo) {
            self.want_files(repo, ctx);
        }
    }

    /// Lists that came back from their threads (call once a frame).
    pub fn poll(&mut self) {
        for (repo, f) in &mut self.files {
            if let Some(rx) = &f.rx {
                if let Ok(list) = rx.try_recv() {
                    f.list = list;
                    f.rx = None;
                    self.fresh.push(repo.clone());
                }
            }
        }
    }

    /// The files of `repo` read so far.
    pub fn files(&self, repo: &Path) -> &[String] {
        self.files.get(repo).map_or(&[], |f| f.list.as_slice())
    }

    /// Projects whose file list arrived since the last call.
    pub fn take_fresh(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.fresh)
    }
}

// ---------------------------------------------------------------------------
// Top bar pieces
// ---------------------------------------------------------------------------

/// The jump bar in the middle of the top bar: looks like a search field, opens the palette.
pub fn jump_bar(ui: &mut egui::Ui, width: f32) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    let painter = ui.painter();
    let hover = resp.hovered();
    painter.rect(
        rect,
        10.0,
        if hover { p.raised } else { p.stripe },
        Stroke::new(1.0, if hover { p.border_strong } else { p.border }),
        egui::StrokeKind::Inside,
    );
    crate::icons::paint(
        painter,
        "search",
        pos2(rect.left() + 18.0, rect.center().y),
        15.0,
        p.faint,
    );
    // the shortcut in a small key cap
    let key = jump_shortcut();
    let kg = painter.layout_no_wrap(key, FontId::proportional(11.0), p.subtext);
    let kr = Rect::from_min_size(
        pos2(
            rect.right() - 10.0 - kg.size().x - 10.0,
            rect.center().y - 10.0,
        ),
        vec2(kg.size().x + 10.0, 20.0),
    );
    painter.rect(
        kr,
        5.0,
        p.raised,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        pos2(kr.left() + 5.0, kr.center().y - kg.size().y / 2.0),
        kg,
        p.subtext,
    );
    let text = if width > 340.0 {
        "Search files, chats, tasks and commands"
    } else if width > 230.0 {
        "Files, chats, tasks, commands…"
    } else {
        "Go to…"
    };
    let clip = Rect::from_min_max(rect.min, pos2(kr.left() - 6.0, rect.bottom()));
    painter.with_clip_rect(clip).text(
        pos2(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        if hover { p.subtext } else { p.faint },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The bell's popup: review requests, then the notification log (newest first).
/// Returns true when "Open inbox" was clicked.
pub fn bell_popup(ui: &mut egui::Ui, st: &mut ShellState, reviews: usize) -> bool {
    let p = pal(ui);
    let mut inbox = false;
    ui.set_min_width(360.0);
    ui.set_max_width(420.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Notifications").strong().color(p.text_strong));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !st.notes.is_empty() && ui.small_button("Clear").clicked() {
                st.notes.clear();
            }
        });
    });
    ui.separator();
    if reviews > 0
        && ui
            .button(format!(
                "📥  {reviews} pull request(s) wait for your review — open the inbox"
            ))
            .clicked()
    {
        inbox = true;
        ui.close();
    }
    if st.notes.is_empty() {
        ui.label(
            RichText::new("Nothing yet — messages about jobs, agents and CI show up here.")
                .color(p.faint),
        );
    }
    let now = chrono::Utc::now().timestamp();
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for n in st.notes.iter().rev() {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(if n.ok { "✔" } else { "⚠" }).color(if n.ok {
                        p.green
                    } else {
                        p.red
                    }));
                    ui.add(egui::Label::new(RichText::new(&n.text).color(p.text)).wrap());
                });
                ui.label(RichText::new(model::ago(n.at, now)).small().color(p.faint));
                ui.add_space(4.0);
            }
        });
    st.unread = 0;
    inbox
}

/// A small spinning arc (a working chat), painted so it never depends on fonts.
pub fn paint_spinner(ui: &egui::Ui, center: egui::Pos2, radius: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let n = 16;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|k| {
            let a = start + k as f32 / n as f32 * std::f32::consts::PI * 1.4;
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    ui.painter()
        .circle_stroke(center, radius, Stroke::new(1.6, theme::alpha(color, 0.25)));
    ui.painter()
        .add(egui::Shape::line(pts, Stroke::new(1.8, color)));
    ui.ctx().request_repaint_after(Duration::from_millis(60));
}

/// A thin progress bar; `None` = an animated "busy" stripe.
pub fn progress_bar(ui: &mut egui::Ui, fraction: Option<f32>, color: Color32) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, p.surface1);
    match fraction {
        Some(f) => {
            let w = rect.width() * f.clamp(0.0, 1.0);
            painter.rect_filled(
                Rect::from_min_size(rect.min, vec2(w.max(4.0), rect.height())),
                2.0,
                color,
            );
        }
        None => {
            let t = ui.input(|i| i.time) as f32;
            let seg = rect.width() * 0.3;
            let x = (t * 0.6).fract() * (rect.width() + seg) - seg;
            let r = Rect::from_min_max(
                pos2((rect.left() + x).max(rect.left()), rect.top()),
                pos2((rect.left() + x + seg).min(rect.right()), rect.bottom()),
            );
            if r.width() > 0.0 {
                painter.rect_filled(r, 2.0, color);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
    }
}
