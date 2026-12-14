//! The inspector's Preview tab: the chat's dev server (the first address its runs printed), a
//! page of its own (`site/index.html` — served live by `crate::liveserve`: it reloads by itself
//! when the page or a file it uses changes) or any address, in a browser inside the window
//! (`crate::browser`, macOS). Back / forward / reload, the address bar (an address, or a file of
//! the chat's copy), Desktop · Tablet · Phone widths, Pick (click an element of the page: its
//! selector, text and size go into the message box) and the page's console errors / warnings
//! (Send to chat). Elsewhere than macOS: the address and Open in browser.

use super::{model, Cx, Look};
use crate::agents::{Role, Task};
use crate::browser::{self, Cmd, Event};
use crate::liveserve;
use eframe::egui;
use egui::{vec2, Margin, RichText};
use std::path::{Path, PathBuf};

/// The Preview tab's state (per chat, not saved).
#[derive(Default)]
pub struct PreviewState {
    /// The page shown.
    pub url: String,
    /// The address bar's text.
    pub input: String,
    /// 0 Desktop (the whole tab), 1 Tablet (820 pt), 2 Phone (390 pt).
    pub device: usize,
    /// Pick element is on.
    pub picking: bool,
    /// The page's console errors / warnings, newest last: (error, text).
    pub console: Vec<(bool, String)>,
    /// A line over the page for a few seconds ("Reloaded — the agent changed 2 files").
    pub note: Option<(String, std::time::Instant)>,
    /// The chat's pages (what it made or named) for the empty tab, read at this log length.
    pages: Option<(usize, Vec<String>)>,
    /// Dev only (`FOXGIT_PREVIEW_PNG=<path>`): a picture of the page once it loaded goes to
    /// that file — 0 waiting for the page, 1 asked, 2 written.
    #[cfg(debug_assertions)]
    pub demo_png: u8,
}

impl PreviewState {
    /// Show `url` (it loads in the browser now).
    pub fn go(&mut self, key: u64, url: String) {
        self.input = shown(&url);
        self.url = url.clone();
        browser::command(key, Cmd::Load(url));
    }
}

/// What the address bar shows for `url`: a live page's path in its folder, else the address.
pub fn shown(url: &str) -> String {
    match liveserve::file_of(url) {
        Some((_, rel)) if rel.is_empty() => "./".into(),
        Some((_, rel)) => rel,
        None => url.to_string(),
    }
}

/// A file the chat names (`site/index.html`, an absolute path, `file://…`) on disk.
fn path_of(worktree: &Path, f: &str) -> PathBuf {
    let f = f.strip_prefix("file://").unwrap_or(f);
    let p = Path::new(f);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        worktree.join(p)
    }
}

/// The live address of a file or folder the chat names: from the chat's copy when it's in
/// there (links between its pages work), else from the file's own folder.
pub fn live_url(worktree: &Path, f: &str) -> Result<String, String> {
    let abs = path_of(worktree, f);
    let rel_in = |root: &Path, abs: &Path| -> Option<String> {
        abs.strip_prefix(root).ok().map(|r| {
            r.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
    };
    if let Some(rel) = rel_in(worktree, &abs) {
        return liveserve::url_for(worktree, &rel);
    }
    // the same folder under another name (macOS's /tmp → /private/tmp …)
    if let (Ok(w), Ok(a)) = (worktree.canonicalize(), abs.canonicalize()) {
        if let Some(rel) = rel_in(&w, &a) {
            return liveserve::url_for(&w, &rel);
        }
    }
    if abs.is_dir() {
        return liveserve::url_for(&abs, "");
    }
    match (abs.parent(), abs.file_name()) {
        (Some(dir), Some(name)) => liveserve::url_for(dir, &name.to_string_lossy()),
        _ => Err(format!("Can't preview {f}")),
    }
}

/// What the address bar's text names on disk, when it's a file or folder (of the live page's
/// folder, the chat's copy, or an absolute path) rather than an address.
fn typed_file(worktree: &Path, live_root: Option<&Path>, input: &str) -> Option<PathBuf> {
    let s = input.trim();
    let local = s.strip_prefix("file://");
    let s = local.unwrap_or(s);
    if s.is_empty() || (local.is_none() && s.contains("://")) {
        return None;
    }
    let p = Path::new(s);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    let s = s.strip_prefix("./").unwrap_or(s);
    live_root
        .into_iter()
        .chain([worktree])
        .map(|r| r.join(s))
        .find(|a| a.exists())
}

/// Pages the chat made or named (newest first, each once, still there).
fn chat_pages(t: &Task) -> Vec<String> {
    let mut all = Vec::new();
    for l in &t.log {
        match l.role {
            Role::Tool => {
                if let model::Tool::Edit(p) = model::tool(&l.text) {
                    all.push(p);
                }
            }
            Role::Agent => all.extend(model::mentioned_files(&l.text)),
            _ => {}
        }
    }
    let mut out: Vec<String> = Vec::new();
    for f in all.into_iter().rev() {
        if crate::preview::is_live_page(&f) && !out.contains(&f) {
            out.push(f);
        }
    }
    out.retain(|f| path_of(&t.worktree, f).is_file());
    out.truncate(6);
    out
}

/// Width of the page for a device (None = all there is).
fn device_width(device: usize) -> Option<f32> {
    match device {
        1 => Some(820.0),
        2 => Some(390.0),
        _ => None,
    }
}

/// The part of the page a picked element's picture shows: the element and 12 px around it.
pub fn pick_rect(origin: (f64, f64), size: (u32, u32)) -> [f64; 4] {
    const PAD: f64 = 12.0;
    let x = (origin.0 - PAD).max(0.0);
    let y = (origin.1 - PAD).max(0.0);
    [
        x,
        y,
        size.0 as f64 + (origin.0 - x) + PAD,
        size.1 as f64 + (origin.1 - y) + PAD,
    ]
}

/// What Pick puts in the message box.
pub fn picked_text(url: &str, selector: &str, text: &str, size: (u32, u32)) -> String {
    let what = if text.is_empty() {
        String::new()
    } else {
        let short: String = text.chars().take(80).collect();
        format!(" (“{}”)", short.replace('\n', " "))
    };
    format!(
        "In the preview ({url}), the element `{selector}`{what}, {}×{} px: ",
        size.0, size.1
    )
}

/// What Send to chat puts in the message box: the page's console lines.
pub fn console_text(url: &str, lines: &[(bool, String)]) -> String {
    let body: Vec<String> = lines
        .iter()
        .rev()
        .take(12)
        .rev()
        .map(|(err, t)| format!("{} {t}", if *err { "error:" } else { "warning:" }))
        .collect();
    format!(
        "The preview's console ({url}) shows:\n```\n{}\n```\nFind the cause and fix it.",
        body.join("\n")
    )
}

pub(super) fn show(ui: &mut egui::Ui, t: &mut Task, cx: &mut Cx, lk: &Look) {
    let p = lk.p;
    let key = t.id;
    // the chat's dev server: the first address one of its runs printed
    let run_url = t
        .run
        .sessions()
        .into_iter()
        .filter(|s| s.alive)
        .find_map(|s| s.url);
    let st = &mut t.x.wb.preview;
    if st.url.is_empty() {
        if let Some(u) = &run_url {
            st.url = u.clone();
            st.input = u.clone();
        }
    }
    for e in browser::take_events(key) {
        match e {
            Event::Location(u) => {
                st.input = shown(&u);
                st.url = u;
                #[cfg(debug_assertions)]
                if st.demo_png == 0 && std::env::var_os("FOXGIT_PREVIEW_PNG").is_some() {
                    st.demo_png = 1;
                    browser::command(
                        key,
                        Cmd::Snapshot {
                            rect: None,
                            what: "demo".into(),
                        },
                    );
                }
            }
            Event::Picked {
                selector,
                text,
                origin,
                size,
            } => {
                st.picking = false;
                let line = picked_text(&st.url, &selector, &text, size);
                if !t.input.is_empty() && !t.input.ends_with(char::is_whitespace) {
                    t.input.push(' ');
                }
                t.input.push_str(&line);
                t.x.wb.focus_input = true;
                // and a picture of it (a little room around), attached
                browser::command(
                    key,
                    Cmd::Snapshot {
                        rect: Some(pick_rect(origin, size)),
                        what: selector,
                    },
                );
            }
            #[cfg(debug_assertions)]
            Event::Snapshot { png, what } if what == "demo" => {
                if let Some(path) = std::env::var_os("FOXGIT_PREVIEW_PNG") {
                    let _ = std::fs::write(path, &png);
                }
                st.demo_png = 2;
            }
            Event::Snapshot { png, what } => {
                let stem = if what.is_empty() {
                    "preview"
                } else {
                    "preview-pick"
                };
                match crate::agents::attach::stage_png(&png, stem) {
                    Ok(m) => {
                        if !t.x.wb.attached.contains(&m) {
                            t.x.wb.attached.push(m);
                        }
                        t.x.wb.focus_input = true;
                    }
                    Err(e) => cx.notify(e),
                }
            }
            Event::Console { error, text } => {
                st.console.push((error, text));
                if st.console.len() > 50 {
                    st.console.remove(0);
                }
            }
        }
    }
    // the chat's pages, for the empty tab (read again when the log grows)
    let worktree = t.worktree.clone();
    if t.x.wb.preview.url.is_empty()
        && t.x
            .wb
            .preview
            .pages
            .as_ref()
            .is_none_or(|(n, _)| *n != t.log.len())
    {
        let pages = chat_pages(t);
        t.x.wb.preview.pages = Some((t.log.len(), pages));
    }
    let st = &mut t.x.wb.preview;
    // ---- the bar: ← → ↻ · address · Desktop | Tablet | Phone · Pick · open outside
    egui::Panel::top(("agent_wb_preview_bar", key))
        .frame(egui::Frame::new().fill(lk.bg).inner_margin(Margin::symmetric(8, 6)))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let has = !st.url.is_empty();
                if crate::nav::icon_button(ui, "left", 0, false, 26.0)
                    .on_hover_text("Back")
                    .clicked()
                {
                    browser::command(key, Cmd::Back);
                }
                if crate::nav::icon_button(ui, "right", 0, false, 26.0)
                    .on_hover_text("Forward")
                    .clicked()
                {
                    browser::command(key, Cmd::Forward);
                }
                if crate::nav::icon_button(ui, "refresh", 0, false, 26.0)
                    .on_hover_text("Reload")
                    .clicked()
                    && has
                {
                    browser::command(key, Cmd::Reload);
                }
                ui.add_space(4.0);
                // a page of the chat's own, served live: it reloads by itself
                let live = liveserve::file_of(&st.url);
                if live.is_some() {
                    super::pill(
                        ui,
                        "● Live",
                        p.green,
                        crate::theme::alpha(p.green, 0.12),
                        crate::theme::alpha(p.green, 0.35),
                    )
                    .on_hover_text(
                        "Served from the chat's files — it reloads by itself when the page or a file it uses changes",
                    );
                }
                let right = 6.0 * 28.0 + 14.0;
                let r = ui.add(
                    egui::TextEdit::singleline(&mut st.input)
                        .hint_text("localhost:5173, a file like site/index.html, or any address")
                        .font(egui::FontId::monospace(12.0))
                        .desired_width((ui.available_width() - right).max(80.0)),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let root = live.as_ref().map(|(r, _)| r.as_path());
                    if let Some(abs) = typed_file(&worktree, root, &st.input) {
                        match live_url(&worktree, &abs.to_string_lossy()) {
                            Ok(u) => st.go(key, u),
                            Err(e) => cx.notify(e),
                        }
                    } else {
                        let u = browser::normalize_url(&st.input);
                        if !u.is_empty() {
                            st.go(key, u);
                        }
                    }
                }
                ui.add_space(4.0);
                for (k, (icon, tip)) in [
                    ("monitor", "Desktop — the whole tab"),
                    ("tablet", "Tablet — 820 pt wide"),
                    ("phone", "Phone — 390 pt wide"),
                ]
                .into_iter()
                .enumerate()
                {
                    if crate::nav::icon_button(ui, icon, 0, st.device == k, 26.0)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        st.device = k;
                    }
                }
                if crate::nav::icon_button(ui, "pointer", 0, st.picking, 26.0)
                    .on_hover_text("Pick an element of the page — its selector, text and size go into the message box")
                    .clicked()
                    && has
                {
                    st.picking = !st.picking;
                    browser::command(key, Cmd::Pick(st.picking));
                }
                if crate::nav::icon_button(ui, "camera", 0, false, 26.0)
                    .on_hover_text("A picture of the page — attached to the message")
                    .clicked()
                    && has
                {
                    browser::command(
                        key,
                        Cmd::Snapshot {
                            rect: None,
                            what: String::new(),
                        },
                    );
                }
                if crate::nav::icon_button(ui, "upright", 0, false, 26.0)
                    .on_hover_text("Open in your browser")
                    .clicked()
                    && has
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(st.url.clone()));
                }
            });
        });
    // ---- the console strip
    let errors = st.console.iter().filter(|c| c.0).count();
    let warnings = st.console.len() - errors;
    let mut send = false;
    egui::Panel::bottom(("agent_wb_preview_console", key))
        .frame(
            egui::Frame::new()
                .fill(lk.panel)
                .inner_margin(Margin::symmetric(10, 5)),
        )
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Console").size(12.0).color(p.subtext));
                let (txt, c) = match (errors, warnings) {
                    (0, 0) => ("no errors".to_string(), p.faint),
                    (e, 0) => (format!("{e} error(s)"), p.red),
                    (0, w) => (format!("{w} warning(s)"), p.yellow),
                    (e, w) => (format!("{e} error(s) · {w} warning(s)"), p.red),
                };
                let r = ui.label(RichText::new(txt).size(12.0).color(c));
                if let Some((_, last)) = st.console.last() {
                    r.on_hover_text(last.as_str());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !st.console.is_empty() {
                        if ui
                            .small_button("Clear")
                            .on_hover_text("Forget these lines")
                            .clicked()
                        {
                            st.console.clear();
                        }
                        if ui
                            .small_button("Send to chat")
                            .on_hover_text("Put them in the message box for the agent")
                            .clicked()
                        {
                            send = true;
                        }
                    }
                });
            });
        });
    // ---- the page
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(lk.panel))
        .show(ui, |ui| {
            let area = ui.available_rect_before_wrap();
            if st.url.is_empty() {
                let pages = st.pages.as_ref().map(|(_, v)| v.clone()).unwrap_or_default();
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No page yet").size(14.0).color(p.text));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Start the chat's dev server (Terminal ▸ Run app) — its address shows here by itself — or type an address or a file of the chat above.",
                        )
                        .size(12.5)
                        .color(p.subtext),
                    );
                    if !pages.is_empty() {
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new("Pages in this chat — live, they reload by themselves")
                                .size(12.0)
                                .color(p.faint),
                        );
                        ui.add_space(4.0);
                        for f in &pages {
                            if super::button(ui, &format!("▶  {f}"), super::Btn::Plain, true)
                                .on_hover_text("Show it here, live")
                                .clicked()
                            {
                                match live_url(&worktree, f) {
                                    Ok(u) => st.go(key, u),
                                    Err(e) => cx.notify(e),
                                }
                            }
                        }
                    }
                });
                return;
            }
            if !browser::supported() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("The built-in preview is on macOS for now")
                            .size(13.0)
                            .color(p.subtext),
                    );
                    ui.add_space(6.0);
                    if ui.button(format!("Open {} in your browser", st.url)).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(st.url.clone()));
                    }
                });
                return;
            }
            let w = device_width(st.device).map_or(area.width(), |d| d.min(area.width()));
            // a note shows for a few seconds in a strip over the page (the page is a native
            // view: nothing of egui's can sit on it)
            let note = st
                .note
                .as_ref()
                .filter(|(_, at)| at.elapsed().as_secs() < 4)
                .map(|(n, _)| n.clone());
            if note.is_none() {
                st.note = None;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            }
            let top = if note.is_some() { 24.0 } else { 0.0 };
            if let Some(n) = &note {
                let strip = egui::Rect::from_min_size(area.min, vec2(area.width(), top));
                ui.painter().rect_filled(strip, 0.0, lk.run_fill);
                ui.painter().text(
                    strip.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("↻ {n}"),
                    egui::FontId::proportional(12.0),
                    p.accent_hover,
                );
            }
            let area = egui::Rect::from_min_max(egui::pos2(area.left(), area.top() + top), area.max);
            let page = egui::Rect::from_center_size(area.center(), vec2(w, area.height()));
            ui.allocate_rect(area, egui::Sense::hover());
            if w < area.width() {
                ui.painter().rect_stroke(
                    page.expand(1.0),
                    0.0,
                    egui::Stroke::new(1.0, lk.line),
                    egui::StrokeKind::Outside,
                );
            }
            browser::place(key, page, &st.url);
        });
    if send {
        let text = console_text(&st.url, &st.console);
        st.console.clear();
        if !t.input.is_empty() && !t.input.ends_with('\n') {
            t.input.push('\n');
        }
        t.input.push_str(&text);
        t.x.wb.focus_input = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_files_are_served_live() {
        let d = std::env::temp_dir().join(format!("foxlayers-typed-{}", std::process::id()));
        std::fs::create_dir_all(d.join("site")).unwrap();
        std::fs::write(d.join("site/index.html"), "<p>hi").unwrap();
        // a file of the chat's copy (./ or not), an absolute path, file://
        assert_eq!(
            typed_file(&d, None, "site/index.html"),
            Some(d.join("site/index.html"))
        );
        assert_eq!(
            typed_file(&d, None, "./site/index.html"),
            Some(d.join("site/index.html"))
        );
        let abs = d.join("site/index.html").to_string_lossy().into_owned();
        assert_eq!(typed_file(&d, None, &abs), Some(d.join("site/index.html")));
        assert_eq!(
            typed_file(&d, None, &format!("file://{abs}")),
            Some(d.join("site/index.html"))
        );
        // addresses aren't files
        assert_eq!(typed_file(&d, None, "localhost:5173"), None);
        assert_eq!(typed_file(&d, None, "https://example.com/site"), None);
        assert_eq!(typed_file(&d, None, "nope.html"), None);
        // the live address shows the file's path in the address bar
        let url = live_url(&d, "site/index.html").unwrap();
        assert!(url.starts_with("http://127.0.0.1:"));
        assert_eq!(shown(&url), "site/index.html");
        assert_eq!(shown("http://localhost:5173/"), "http://localhost:5173/");
        // a file outside the copy: from its own folder
        let other =
            std::env::temp_dir().join(format!("foxlayers-typed-out-{}", std::process::id()));
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("a.html"), "<p>a").unwrap();
        let url = live_url(&d, &other.join("a.html").to_string_lossy()).unwrap();
        assert_eq!(shown(&url), "a.html");
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn what_preview_puts_in_the_message_box() {
        assert_eq!(
            picked_text("http://localhost:5173/checkout", "button.pay", "Pay ฿940", (452, 46)),
            "In the preview (http://localhost:5173/checkout), the element `button.pay` (“Pay ฿940”), 452×46 px: "
        );
        assert_eq!(
            picked_text("u", "div", "", (10, 20)),
            "In the preview (u), the element `div`, 10×20 px: "
        );
        let lines: Vec<(bool, String)> =
            (0..20).map(|i| (i % 2 == 0, format!("line {i}"))).collect();
        let t = console_text("u", &lines);
        assert!(t.starts_with("The preview's console (u) shows:"));
        assert!(t.contains("error: line 18") && t.contains("warning: line 19"));
        assert!(!t.contains("line 7"), "only the last twelve");
        assert_eq!(device_width(0), None);
        // a picked element's picture: 12 px around it, never past the page's top left
        assert_eq!(
            pick_rect((24.0, 310.0), (452, 46)),
            [12.0, 298.0, 476.0, 70.0]
        );
        assert_eq!(pick_rect((4.0, 0.0), (100, 20)), [0.0, 0.0, 116.0, 32.0]);
        assert_eq!(device_width(2), Some(390.0));
    }
}
