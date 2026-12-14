//! File preview: rendered Markdown (markdown.rs), pictures (imagediff.rs's cache) and plain text
//! with line numbers. Used by the diff header's **Preview** toggle on Markdown files (renders
//! the new version) and by the agent chats' Files tab.

use crate::app::RepoTab;
use crate::git::{ChangeKind, DiffTarget, FileDiff};
use crate::imagediff::{self, Got, Source};
use crate::theme::pal;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense};
use std::path::Path;
use std::sync::Arc;

/// Text files above this aren't read for a preview.
pub const MAX_TEXT: u64 = 2 << 20;
/// Lines shown in a text preview.
const MAX_LINES: usize = 50_000;

/// How a path is previewed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Markdown,
    Image,
    Text,
}

pub fn kind_of(path: &str) -> Kind {
    let lower = path.to_ascii_lowercase();
    if imagediff::is_image(path) {
        Kind::Image
    } else if [".md", ".markdown", ".mdown", ".mkd", ".mdx"]
        .iter()
        .any(|e| lower.ends_with(e))
    {
        Kind::Markdown
    } else {
        Kind::Text
    }
}

/// What a preview shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Markdown(String),
    Image(Source),
    /// Lines, tabs expanded (lossy UTF-8).
    Text(Vec<String>),
    /// Not text (NUL bytes); its size.
    Binary(u64),
    TooLarge(u64),
    Missing,
    Error(String),
}

/// Binary = a NUL byte in the first 8 KB (git's rule).
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

/// The preview of `bytes` read from `path` (pictures are loaded separately, see [`file`]).
pub fn from_bytes(path: &str, bytes: &[u8]) -> Content {
    if looks_binary(bytes) {
        return Content::Binary(bytes.len() as u64);
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match kind_of(path) {
        Kind::Markdown => Content::Markdown(text.to_string()),
        _ => Content::Text(
            text.lines()
                .take(MAX_LINES)
                .map(|l| l.trim_end_matches('\r').replace('\t', "    "))
                .collect(),
        ),
    }
}

/// Preview of a working-copy file (`rel` is its path in the repository).
pub fn file(abs: &Path, rel: &str) -> Content {
    let Ok(md) = std::fs::metadata(abs) else {
        return Content::Missing;
    };
    if !md.is_file() {
        return Content::Missing;
    }
    if kind_of(rel) == Kind::Image {
        return Source::file(abs).map_or(Content::Missing, Content::Image);
    }
    if md.len() > MAX_TEXT {
        return Content::TooLarge(md.len());
    }
    match std::fs::read(abs) {
        Ok(b) => from_bytes(rel, &b),
        Err(e) => Content::Error(e.to_string()),
    }
}

/// Show a preview filling the space left. `salt` keeps scroll positions apart.
pub fn show(ui: &mut egui::Ui, content: &Content, salt: impl std::hash::Hash + std::fmt::Debug) {
    let p = pal(ui);
    let center = |ui: &mut egui::Ui, text: String, color: Color32| {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new(text).color(color));
        });
    };
    match content {
        Content::Markdown(text) => {
            egui::ScrollArea::vertical()
                .id_salt(("preview_md", &salt))
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(860.0_f32.min(ui.available_width()));
                            if text.trim().is_empty() {
                                ui.label(RichText::new("Empty file").weak());
                            } else {
                                crate::markdown::show(ui, text);
                            }
                        });
                });
        }
        Content::Text(lines) => text_lines(ui, lines, salt),
        Content::Image(src) => picture(ui, src),
        Content::Binary(n) => center(
            ui,
            format!("Binary file ({}) — no preview", imagediff::human_size(*n)),
            p.subtext,
        ),
        Content::TooLarge(n) => center(
            ui,
            format!(
                "Too large to preview ({}, the limit is {})",
                imagediff::human_size(*n),
                imagediff::human_size(MAX_TEXT)
            ),
            p.subtext,
        ),
        Content::Missing => center(ui, "The file isn't there any more".into(), p.subtext),
        Content::Error(e) => center(ui, e.clone(), p.red),
    }
}

/// A file that can be shown as a picture: an image, or (macOS) the rendered look of a page,
/// an SVG or a PDF.
pub fn pictured(path: &str) -> bool {
    imagediff::is_image(path) || crate::quicklook::renders(path)
}

/// The picture of a file: an image as it is, a page / SVG / PDF as rendered (None = still
/// rendering).
fn picture_source(ctx: &egui::Context, abs: &Path) -> Option<Result<Source, String>> {
    let path = abs.to_string_lossy();
    if imagediff::is_image(&path) {
        return Some(Source::file(abs).ok_or_else(|| "The file isn't there".to_string()));
    }
    match crate::quicklook::get(ctx, abs) {
        crate::quicklook::Got::Busy => None,
        crate::quicklook::Got::Ready(png) => {
            Some(Source::file(&png).ok_or_else(|| "The render is gone".to_string()))
        }
        crate::quicklook::Got::Failed(e) => Some(Err(e)),
    }
}

/// The rendered look of a page / SVG / PDF filling the space left (the Files tab's Rendered).
pub fn rendered(ui: &mut egui::Ui, abs: &Path) {
    let p = pal(ui);
    match picture_source(ui.ctx(), abs) {
        Some(Ok(src)) => picture(ui, &src),
        Some(Err(e)) => {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(e).color(p.red));
            });
        }
        None => {
            ui.centered_and_justified(|ui| {
                ui.add(egui::Spinner::new().size(18.0));
            });
        }
    }
}

/// A small clickable picture of a file in a box of `size` (an agent's images and pages in the
/// chat); a spinner while it loads or renders.
pub fn thumb(ui: &mut egui::Ui, abs: &Path, size: egui::Vec2) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 8.0, p.surface0);
    let inner = rect.shrink(4.0);
    match picture_source(ui.ctx(), abs) {
        Some(Ok(src)) => {
            let got = imagediff::images(ui.ctx())
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(ui.ctx(), &src);
            match got {
                Got::Ready(pic) => {
                    let s = pic.size_vec();
                    let scale = (inner.width() / s.x).min(inner.height() / s.y).min(4.0);
                    let r = egui::Rect::from_center_size(inner.center(), s * scale);
                    painter.image(
                        pic.tex.id(),
                        r,
                        egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                Got::Loading => {
                    ui.put(
                        egui::Rect::from_center_size(rect.center(), vec2(18.0, 18.0)),
                        egui::Spinner::new().size(14.0),
                    );
                }
                Got::Failed(_) => {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "no preview",
                        FontId::proportional(11.0),
                        p.faint,
                    );
                }
            }
        }
        Some(Err(_)) => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no preview",
                FontId::proportional(11.0),
                p.faint,
            );
        }
        None => {
            ui.put(
                egui::Rect::from_center_size(rect.center(), vec2(18.0, 18.0)),
                egui::Spinner::new().size(14.0),
            );
        }
    }
    painter.rect_stroke(
        rect,
        8.0,
        egui::Stroke::new(1.0, if resp.hovered() { p.accent } else { p.border }),
        egui::StrokeKind::Inside,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Pictures shown big over the window (one clicked in a chat): ‹ › or the arrow keys go
/// between them; Esc, × or a click beside it closes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Viewer {
    /// (the path as the chat names it, the file)
    pub files: Vec<(String, std::path::PathBuf)>,
    pub at: usize,
}

/// What the viewer asks for besides itself.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewerOut {
    /// Show the file in the Files tab.
    Files(String),
    /// A page: in the Preview tab, live.
    Live(String),
    /// Mark the picture up (`agents::markup`) and attach it to the chat's message.
    MarkUp(std::path::PathBuf),
}

/// Draw the viewer (if any); `v` becomes None when it closes.
pub fn viewer(ctx: &egui::Context, v: &mut Option<Viewer>) -> Option<ViewerOut> {
    let st = v.as_mut()?;
    if st.files.is_empty() {
        *v = None;
        return None;
    }
    st.at = st.at.min(st.files.len() - 1);
    let n = st.files.len();
    let mut out = None;
    let mut close = false;
    if n > 1 && !egui::Popup::is_any_open(ctx) {
        ctx.input(|i| {
            if i.key_pressed(egui::Key::ArrowRight) {
                st.at = (st.at + 1) % n;
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                st.at = (st.at + n - 1) % n;
            }
        });
    }
    let (name, abs) = st.files[st.at].clone();
    let screen = ctx.content_rect();
    let w = (screen.width() - 80.0).clamp(320.0, 1500.0);
    let h = (screen.height() - 150.0).max(200.0);
    let r = egui::Modal::new(egui::Id::unique("picture_viewer")).show(ctx, |ui| {
        let p = pal(ui);
        ui.set_width(w);
        // the picture as a file (an image, or a page's rendered look) can be marked up
        let markable = match picture_source(ui.ctx(), &abs) {
            Some(Ok(Source::File(f, ..))) => Some(f),
            _ => None,
        };
        // name · n of m · the buttons
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(
                egui::Label::new(
                    RichText::new(&name)
                        .monospace()
                        .size(13.0)
                        .color(p.text_strong),
                )
                .truncate(),
            )
            .on_hover_text(abs.display().to_string());
            if n > 1 {
                ui.label(
                    RichText::new(format!("{} of {n}", st.at + 1))
                        .size(12.0)
                        .color(p.faint),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                use crate::look::{button, Kind};
                if button(ui, "x", "", Kind::Secondary, true, true)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    close = true;
                }
                if button(ui, "", "Reveal", Kind::Secondary, true, true)
                    .on_hover_text("Show it in the file manager")
                    .clicked()
                {
                    crate::tabs::reveal_in_file_manager(&abs);
                }
                if button(ui, "upright", "Open", Kind::Secondary, true, true)
                    .on_hover_text("Open it with its app")
                    .clicked()
                {
                    let _ = crate::desktop::open_with_system(&abs);
                }
                if button(ui, "file", "Show in Files", Kind::Secondary, true, true)
                    .on_hover_text("The file in the chat's Files tab")
                    .clicked()
                {
                    out = Some(ViewerOut::Files(name.clone()));
                }
                if let Some(f) = &markable {
                    if button(ui, "", "Mark up & attach", Kind::Secondary, true, true)
                        .on_hover_text(
                            "Draw boxes, arrows and numbered notes on it, then attach it to your message",
                        )
                        .clicked()
                    {
                        out = Some(ViewerOut::MarkUp(f.clone()));
                    }
                }
                if is_live_page(&name)
                    && button(ui, "play", "Live preview", Kind::Primary, true, true)
                        .on_hover_text(
                            "The page in the Preview tab — links and scripts work, and it reloads by itself when its files change",
                        )
                        .clicked()
                {
                    out = Some(ViewerOut::Live(name.clone()));
                }
            });
        });
        ui.add_space(6.0);
        // the picture, as big as it fits (never blown up past 4×)
        let (area, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        ui.painter().rect_filled(area, 8.0, p.surface0);
        let painter = ui.painter_at(area);
        match picture_source(ui.ctx(), &abs) {
            Some(Ok(src)) => {
                let got = imagediff::images(ui.ctx())
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(ui.ctx(), &src);
                match got {
                    Got::Ready(pic) => {
                        let s = pic.size_vec();
                        let body = area.shrink(10.0);
                        let scale = imagediff::fit(s, body.size(), imagediff::max_zoom(s));
                        let r = egui::Rect::from_center_size(body.center(), s * scale);
                        painter.image(
                            pic.tex.id(),
                            r,
                            egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        painter.text(
                            pos2(area.right() - 10.0, area.bottom() - 8.0),
                            egui::Align2::RIGHT_BOTTOM,
                            pic.info(),
                            FontId::proportional(11.5),
                            p.faint,
                        );
                    }
                    Got::Loading => {
                        ui.put(
                            egui::Rect::from_center_size(area.center(), vec2(24.0, 24.0)),
                            egui::Spinner::new().size(18.0),
                        );
                    }
                    Got::Failed(e) => {
                        painter.text(
                            area.center(),
                            egui::Align2::CENTER_CENTER,
                            e,
                            FontId::proportional(13.0),
                            p.red,
                        );
                    }
                }
            }
            Some(Err(e)) => {
                painter.text(
                    area.center(),
                    egui::Align2::CENTER_CENTER,
                    e,
                    FontId::proportional(13.0),
                    p.red,
                );
            }
            None => {
                ui.put(
                    egui::Rect::from_center_size(area.center(), vec2(24.0, 24.0)),
                    egui::Spinner::new().size(18.0),
                );
            }
        }
        // ‹ › at the sides
        if n > 1 {
            for (left, glyph) in [(true, "‹"), (false, "›")] {
                let c = if left {
                    pos2(area.left() + 26.0, area.center().y)
                } else {
                    pos2(area.right() - 26.0, area.center().y)
                };
                let b = egui::Rect::from_center_size(c, vec2(36.0, 52.0));
                let resp = ui
                    .interact(b, egui::Id::unique(("picture_viewer_step", left)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if left { "Previous (←)" } else { "Next (→)" });
                let fill = if resp.hovered() {
                    Color32::from_black_alpha(150)
                } else {
                    Color32::from_black_alpha(90)
                };
                ui.painter().rect_filled(b, 8.0, fill);
                ui.painter().text(
                    b.center(),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    FontId::proportional(28.0),
                    Color32::WHITE,
                );
                if resp.clicked() {
                    st.at = if left { (st.at + n - 1) % n } else { (st.at + 1) % n };
                }
            }
        }
    });
    if close || out.is_some() || (r.should_close() && !egui::Popup::is_any_open(ctx)) {
        *v = None;
    }
    out
}

/// A page the Preview tab can show live (HTML).
pub fn is_live_page(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

/// A picture fitted into the space left, with its size underneath.
fn picture(ui: &mut egui::Ui, src: &Source) {
    let p = pal(ui);
    let cache = imagediff::images(ui.ctx());
    let got = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(ui.ctx(), src);
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    match got {
        Got::Ready(pic) => {
            let s = pic.size_vec();
            let body = area.shrink2(vec2(12.0, 30.0));
            let scale = imagediff::fit(s, body.size(), imagediff::max_zoom(s));
            let r = egui::Rect::from_center_size(
                pos2(area.center().x, area.top() + 12.0 + s.y * scale / 2.0),
                s * scale,
            );
            ui.painter().rect_filled(r, 0.0, p.surface0);
            ui.painter().image(
                pic.tex.id(),
                r,
                egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            ui.painter().text(
                pos2(area.center().x, r.bottom() + 14.0),
                egui::Align2::CENTER_CENTER,
                pic.info(),
                FontId::proportional(12.0),
                p.subtext,
            );
        }
        Got::Loading => {
            ui.place(
                egui::Rect::from_center_size(area.center(), vec2(24.0, 24.0)),
                egui::Spinner::new().size(18.0),
            );
        }
        Got::Failed(e) => {
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                e,
                FontId::proportional(13.0),
                p.red,
            );
        }
    }
}

/// Plain text with line numbers (virtualized).
fn text_lines(ui: &mut egui::Ui, lines: &[String], salt: impl std::hash::Hash + std::fmt::Debug) {
    let p = pal(ui);
    if lines.is_empty() {
        ui.centered_and_justified(|ui| ui.label(RichText::new("Empty file").weak()));
        return;
    }
    let font = FontId::monospace(12.5);
    let row_h = 18.0;
    let char_w = ui
        .painter()
        .layout_no_wrap("M".into(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let digits = lines.len().to_string().len().max(3);
    let gutter = char_w * digits as f32 + 18.0;
    let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let content_w = gutter + char_w * (widest as f32 + 2.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both()
        .id_salt(("preview_text", salt))
        .auto_shrink(false)
        .show_rows(ui, row_h, lines.len(), |ui, range| {
            let w = content_w.max(ui.available_width());
            for i in range {
                let (rect, _) = ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
                let g = egui::Rect::from_min_size(rect.min, vec2(gutter - 8.0, row_h));
                ui.painter().rect_filled(g, 0.0, p.stripe);
                ui.painter().text(
                    pos2(g.right() - 6.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    (i + 1).to_string(),
                    font.clone(),
                    p.faint,
                );
                ui.painter().text(
                    pos2(rect.left() + gutter, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &lines[i],
                    font.clone(),
                    p.text,
                );
            }
        });
}

// ---------------------------------------------------------------------------
// The diff header's Preview toggle
// ---------------------------------------------------------------------------

fn toggle_id() -> egui::Id {
    egui::Id::unique("diff_markdown_preview")
}

/// The diff of `path` shows the rendered file instead (Preview is on and it's Markdown).
pub fn previewing(ctx: &egui::Context, path: &str) -> bool {
    kind_of(path) == Kind::Markdown && ctx.data(|d| d.get_temp(toggle_id()).unwrap_or(false))
}

/// Diff | Preview switch above a Markdown file's diff (nothing for other files).
pub fn diff_toggle(ui: &mut egui::Ui, path: &str) {
    if kind_of(path) != Kind::Markdown {
        return;
    }
    let on = previewing(ui.ctx(), path);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut i = usize::from(on);
            if crate::filetree::mini_segmented(ui, &["Diff", "Preview"], &mut i) {
                ui.ctx().data_mut(|d| d.insert_temp(toggle_id(), i == 1));
            }
            ui.label(
                RichText::new(if on {
                    "Rendered (the new version)"
                } else {
                    "Markdown"
                })
                .small()
                .color(pal(ui).faint),
            );
        });
    });
}

/// Rendered Markdown in place of the diff when Preview is on; false = show the diff.
pub fn diff_body(ui: &mut egui::Ui, tab: &RepoTab, diff: &FileDiff) -> bool {
    let Some(target) = tab.diff_target.as_ref() else {
        return false;
    };
    let path = match target {
        DiffTarget::Commit { path, .. }
        | DiffTarget::Staged { path }
        | DiffTarget::Unstaged { path } => path,
    };
    if !previewing(ui.ctx(), path) {
        return false;
    }
    let deleted = diff.delta == Some(ChangeKind::Deleted);
    // what to render: the new version (the old one when the file is deleted), and a key that
    // changes with it
    let (key, read): (String, Box<dyn Fn() -> Content>) = match target {
        DiffTarget::Unstaged { path } if !deleted => {
            let abs = tab.path.join(path);
            let stamp = Source::file(&abs)
                .map(|s| format!("{s:?}"))
                .unwrap_or_default();
            let rel = path.clone();
            (stamp, Box::new(move || file(&abs, &rel)))
        }
        _ => {
            let oid = if deleted { diff.oids.0 } else { diff.oids.1 };
            let Some(oid) = oid else {
                return false;
            };
            let repo = tab.path.clone();
            let rel = path.clone();
            (
                oid.to_string(),
                Box::new(move || {
                    match crate::git::Repo::open(&repo).and_then(|r| {
                        r.repo
                            .find_blob(oid)
                            .map(|b| b.content().to_vec())
                            .map_err(|e| e.to_string())
                    }) {
                        Ok(b) if b.len() as u64 > MAX_TEXT => Content::TooLarge(b.len() as u64),
                        Ok(b) => from_bytes(&rel, &b),
                        Err(e) => Content::Error(e),
                    }
                }),
            )
        }
    };
    let id = toggle_id().with("content");
    let cached: Option<(String, Arc<Content>)> = ui.data(|d| d.get_temp(id));
    let content = match cached {
        Some((k, c)) if k == key => c,
        _ => {
            let c = Arc::new(read());
            ui.data_mut(|d| d.insert_temp(id, (key, c.clone())));
            c
        }
    };
    if deleted {
        ui.label(
            RichText::new("Deleted — this is the last version")
                .small()
                .color(pal(ui).subtext),
        );
    }
    show(ui, &content, ("diff", path));
    true
}

/// Dev only (`FOXGIT_DEMO=preview`): the diff header's Preview toggle on.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, k: &str) -> bool {
    if k != "preview" {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(toggle_id(), true));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_of("README.md"), Kind::Markdown);
        assert_eq!(kind_of("docs/Guide.MARKDOWN"), Kind::Markdown);
        assert_eq!(kind_of("a/logo.png"), Kind::Image);
        assert_eq!(kind_of("src/main.rs"), Kind::Text);
        assert_eq!(kind_of("icon.svg"), Kind::Text, "SVG is shown as text");
        assert_eq!(kind_of("Makefile"), Kind::Text);
    }

    #[test]
    fn contents() {
        assert_eq!(
            from_bytes("a.txt", b"one\r\n\ttwo\nthree"),
            Content::Text(vec!["one".into(), "    two".into(), "three".into()])
        );
        assert_eq!(
            from_bytes("R.md", "\u{feff}# Hi\n".as_bytes()),
            Content::Markdown("# Hi\n".into())
        );
        assert_eq!(from_bytes("x.bin", b"ab\0cd"), Content::Binary(5));
        assert_eq!(from_bytes("e.txt", b""), Content::Text(vec![]));
        // not UTF-8: shown lossily rather than refused
        assert_eq!(
            from_bytes("l.txt", b"caf\xe9"),
            Content::Text(vec!["caf\u{fffd}".into()])
        );
    }

    #[test]
    fn reads_working_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("n.md"), "# Notes").unwrap();
        assert_eq!(
            file(&d.path().join("n.md"), "n.md"),
            Content::Markdown("# Notes".into())
        );
        assert_eq!(
            file(&d.path().join("gone.txt"), "gone.txt"),
            Content::Missing
        );
        assert_eq!(file(d.path(), "dir"), Content::Missing);
        std::fs::write(d.path().join("p.png"), b"\x89PNG").unwrap();
        assert!(matches!(
            file(&d.path().join("p.png"), "p.png"),
            Content::Image(Source::File(..))
        ));
    }
}
