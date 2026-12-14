//! The quick panel under the menu bar wolf (macOS; a left click on it — the right click keeps the
//! menu): how the chats are doing (needs you · working · ready for review, each with its button),
//! the plan's usage, and New chat / Open FoxLayers / Settings / Quit. A window of its own
//! (`show_viewport_immediate`, no title bar, rounded on macOS — its windows are see-through —,
//! on top), drawn from `App::ui` — while the main window
//! is hidden `menubar_logic` asks for those passes (`RequestPaintWhileHidden`). It closes on Esc,
//! a click outside it, another click on the wolf, or once one of its buttons was used.

use super::FoxGitApp;
use crate::agents::overview::{Group, Ws};
use crate::nav::model as nm;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, RichText, Sense, Stroke};
use std::path::PathBuf;

const W: f32 = 380.0;
/// Chats listed at most (the most urgent first).
const MAX_ROWS: usize = 6;

#[derive(Default)]
pub(super) struct Popover {
    pub open: bool,
    /// The wolf's bottom centre, in points.
    anchor: egui::Pos2,
    /// The panel's height last frame (it's sized to what it shows).
    h: f32,
    /// It had the keyboard once (losing it after that closes it).
    had_focus: bool,
    opened_at: f64,
    /// Dev only (`FOXGIT_DEMO=…,popover`): drawn inside the main window, for a screenshot.
    pub demo: bool,
}

/// What a button of the panel asked for.
enum Act {
    Open,
    Chat(PathBuf, u64),
    NewChat,
    Usage,
    Settings,
    Quit,
}

impl Popover {
    pub fn toggle(&mut self, anchor: egui::Pos2, now: f64) {
        if self.open {
            self.open = false;
            return;
        }
        *self = Popover {
            open: true,
            anchor,
            h: self.h.max(160.0),
            had_focus: false,
            opened_at: now,
            demo: self.demo,
        };
    }
}

impl FoxGitApp {
    /// Draw the quick panel when it's open (from `App::ui`).
    pub(super) fn popover_ui(&mut self, ctx: &egui::Context, ws: &[Ws]) {
        if !self.popover.open {
            return;
        }
        let monitor = ctx
            .input(|i| i.viewport().monitor_size)
            .unwrap_or(vec2(1440.0, 900.0));
        let a = self.popover.anchor;
        let x = (a.x - W / 2.0).clamp(8.0, (monitor.x - W - 8.0).max(8.0));
        let h = self.popover.h.clamp(120.0, 640.0);
        let builder = egui::ViewportBuilder::default()
            .with_title("FoxLayers")
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_has_shadow(true)
            .with_active(true)
            .with_position(pos2(x, a.y + 6.0))
            .with_inner_size(vec2(W, h));
        let mut acts: Vec<Act> = Vec::new();
        let mut close = false;
        let mut measured = h;
        let now = ctx.input(|i| i.time);
        if self.popover.demo {
            egui::Area::new(egui::Id::unique("quick_panel_demo"))
                .fixed_pos(pos2(x, a.y + 6.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.set_width(W);
                    ui.set_height(h);
                    measured = self.popover_body(ui, ws, &mut acts);
                });
            self.popover.h = measured;
            return;
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("foxlayers_quick_panel"),
            builder,
            |ui, _| {
                let focused = ui.input(|i| i.viewport().focused);
                if focused == Some(true) {
                    self.popover.had_focus = true;
                }
                // a click outside (the app loses the keyboard), Esc, ⌘W
                if (self.popover.had_focus && focused == Some(false))
                    || ui.input(|i| {
                        i.key_pressed(egui::Key::Escape) || i.viewport().close_requested()
                    })
                {
                    close = true;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        measured = self.popover_body(ui, ws, &mut acts);
                    });
            },
        );
        // never got the keyboard (another app kept it): don't hang around for ever
        if !self.popover.had_focus && now - self.popover.opened_at > 20.0 {
            close = true;
        }
        if (measured - self.popover.h).abs() > 1.0 {
            self.popover.h = measured;
            ctx.request_repaint();
        }
        if close || !acts.is_empty() {
            self.popover.open = false;
        }
        for a in acts {
            match a {
                Act::Open => self.menubar.show_window(ctx),
                Act::Chat(repo, id) => {
                    self.menubar.show_window(ctx);
                    self.go_chat(&repo, id, ctx);
                }
                Act::NewChat => {
                    self.menubar.show_window(ctx);
                    self.new_workspace(None);
                }
                Act::Usage => {
                    self.menubar.show_window(ctx);
                    self.usage.open = true;
                }
                Act::Settings => {
                    self.menubar.show_window(ctx);
                    self.settings.open = true;
                }
                Act::Quit => {
                    self.quitting = true;
                    self.menubar.show_window(ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// The panel's content; returns its height.
    fn popover_body(&mut self, ui: &mut egui::Ui, ws: &[Ws], acts: &mut Vec<Act>) -> f32 {
        let p = pal(ui);
        let full = ui.max_rect();
        // the card fills the window — rounded on macOS, where the windows are see-through
        // (`main.rs`), square elsewhere; rounded in the demo too
        let bg = ui.painter().add(egui::Shape::Noop);
        let inner = ui
            .scope_builder(
                egui::UiBuilder::new().max_rect(full.shrink2(vec2(14.0, 12.0))),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    self.popover_header(ui, ws, acts);
                    ui.add_space(2.0);
                    popover_chats(ui, ws, acts);
                    ui.add_space(4.0);
                    let r = ui.painter();
                    let y = ui.cursor().top();
                    r.hline(full.x_range(), y, Stroke::new(1.0, p.border));
                    ui.add_space(8.0);
                    popover_footer(ui, acts);
                },
            )
            .response
            .rect;
        let h = inner.bottom() - full.top() + 12.0;
        let card = egui::Rect::from_min_size(full.min, vec2(full.width(), h));
        let radius = if self.popover.demo || cfg!(target_os = "macos") {
            14.0
        } else {
            0.0
        };
        ui.painter().set(
            bg,
            egui::Shape::Rect(egui::epaint::RectShape::new(
                card.shrink(0.5),
                radius,
                p.base,
                Stroke::new(1.0, p.border_strong),
                egui::StrokeKind::Inside,
            )),
        );
        h
    }

    /// FoxLayers + version, what's going on, and the plan's usage.
    fn popover_header(&mut self, ui: &mut egui::Ui, ws: &[Ws], acts: &mut Vec<Act>) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            let mut job = theme::weighted_job("FoxLayers", 15.0, theme::BOLD, Color32::PLACEHOLDER);
            job.append(
                &format!("  {}", crate::update::VERSION),
                0.0,
                egui::TextFormat::simple(egui::FontId::proportional(11.5), p.faint),
            );
            ui.label(job);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = status_line(ws, p);
                ui.label(RichText::new(text).small().color(color));
            });
        });
        // the plan windows (Claude 5h · 62% …) as thin bars; a click opens the usage window
        let parts = self.usage.chip_parts(true);
        for (text, pct) in parts.iter().take(2) {
            let (rect, r) =
                ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
            let painter = ui.painter();
            let g =
                painter.layout_no_wrap(text.clone(), egui::FontId::proportional(11.0), p.subtext);
            painter.galley(
                pos2(rect.left(), rect.center().y - g.size().y / 2.0),
                g,
                p.subtext,
            );
            if let Some(f) = pct {
                let bar = egui::Rect::from_min_max(
                    pos2(rect.right() - 110.0, rect.center().y - 2.5),
                    pos2(rect.right(), rect.center().y + 2.5),
                );
                painter.rect_filled(bar, 2.5, p.surface1);
                let f = (f / 100.0).clamp(0.0, 1.0);
                let c = if f >= 0.9 {
                    p.red
                } else if f >= 0.7 {
                    p.orange
                } else {
                    p.accent
                };
                painter.rect_filled(
                    egui::Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())),
                    2.5,
                    c,
                );
            }
            if r.on_hover_text("AI usage").clicked() {
                acts.push(Act::Usage);
            }
        }
    }
}

/// "● 2 working · 1 needs you", in the most urgent colour.
fn status_line(ws: &[Ws], p: &theme::Palette) -> (String, Color32) {
    let text = crate::menubar::summary(ws);
    let color = match crate::menubar::mood(ws) {
        crate::menubar::Mood::NeedsYou => p.yellow,
        crate::menubar::Mood::Working => p.accent_hover,
        crate::menubar::Mood::Ready => p.green,
        crate::menubar::Mood::Idle => p.faint,
    };
    (format!("● {text}"), color)
}

/// The chats that want something, by group: a row each (status, title, project, what it's
/// doing) with its button — Answer / Open / Review.
fn popover_chats(ui: &mut egui::Ui, ws: &[Ws], acts: &mut Vec<Act>) {
    let p = pal(ui);
    let groups = [
        (Group::NeedsYou, "Needs you", "Answer"),
        (Group::Working, "Working", "Open"),
        (Group::Ready, "Ready for review", "Review"),
    ];
    let mut shown = 0;
    for (g, title, button) in groups {
        let rows: Vec<&Ws> = ws.iter().filter(|w| w.group == g).collect();
        if rows.is_empty() || shown >= MAX_ROWS {
            continue;
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(title.to_uppercase())
                .size(10.5)
                .color(p.faint)
                .variation("wght", theme::SEMIBOLD),
        );
        for w in rows.into_iter().take(MAX_ROWS - shown) {
            shown += 1;
            if chat_row(ui, w, button) {
                acts.push(Act::Chat(w.repo.clone(), w.id));
            }
        }
    }
    let more = ws
        .iter()
        .filter(|w| matches!(w.group, Group::NeedsYou | Group::Working | Group::Ready))
        .count()
        .saturating_sub(shown);
    if more > 0 {
        ui.label(
            RichText::new(format!("+ {more} more in FoxLayers"))
                .small()
                .color(p.faint),
        );
    }
    if shown == 0 {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No agent is working").color(p.subtext));
            ui.label(
                RichText::new("Start a task and it shows up here")
                    .small()
                    .color(p.faint),
            );
        });
        ui.add_space(8.0);
    }
}

/// One chat: status dot, title · project, the line under it, its button; true = clicked.
fn chat_row(ui: &mut egui::Ui, w: &Ws, button: &str) -> bool {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    let painter = ui.painter();
    if r.hovered() {
        painter.rect_filled(rect.expand2(vec2(6.0, 0.0)), 8.0, p.hover);
    }
    crate::nav::paint_group_dot(
        ui,
        painter,
        pos2(rect.left() + 6.0, rect.top() + 14.0),
        w.group,
        w.why.starts_with("stopped"),
    );
    // the button on the right
    let bg = painter.layout_job(theme::weighted_job(
        button,
        11.5,
        theme::SEMIBOLD,
        Color32::PLACEHOLDER,
    ));
    let bw = bg.size().x + 18.0;
    let brect = egui::Rect::from_min_size(
        pos2(rect.right() - bw, rect.center().y - 11.0),
        vec2(bw, 22.0),
    );
    let primary = w.group == Group::NeedsYou;
    let (fill, fg) = if primary {
        (p.accent, p.on_accent)
    } else {
        (p.surface1, p.text)
    };
    painter.rect_filled(brect, 11.0, fill);
    painter.galley(
        pos2(
            brect.center().x - bg.size().x / 2.0,
            brect.center().y - bg.size().y / 2.0,
        ),
        bg,
        fg,
    );
    // title · project, then what it's doing (+ its clock)
    let x = rect.left() + 18.0;
    let limit = brect.left() - 8.0;
    let project = w
        .repo
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut job = theme::weighted_job(&w.title, 12.5, theme::MEDIUM, Color32::PLACEHOLDER);
    job.append(
        &format!("  {project}"),
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(11.0), p.faint),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((limit - x).max(20.0));
    let tg = painter.layout_job(job);
    painter.galley(pos2(x, rect.top() + 5.0), tg, p.text_strong);
    let mut meta = nm::chat_meta(w);
    let right = nm::chat_right(w);
    if w.group == Group::Working && !right.is_empty() {
        meta = format!("{meta} · {right}");
    }
    let mg = crate::nav::ellipsized(
        painter,
        &meta,
        egui::FontId::proportional(11.0),
        if w.group == Group::NeedsYou {
            p.yellow
        } else {
            p.subtext
        },
        limit - x,
    );
    painter.galley(pos2(x, rect.top() + 24.0), mg, p.subtext);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{}\n{}", w.title, w.branch))
        .clicked()
}

/// New chat · Open … Settings · Quit.
fn popover_footer(ui: &mut egui::Ui, acts: &mut Vec<Act>) {
    use crate::look::{button, Kind};
    ui.horizontal(|ui| {
        if button(ui, "plus", "New chat", Kind::Primary, true, true)
            .on_hover_text("An agent chat in its own copy of a project")
            .clicked()
        {
            acts.push(Act::NewChat);
        }
        if button(ui, "", "Open", Kind::Secondary, true, true)
            .on_hover_text("Open the FoxLayers window")
            .clicked()
        {
            acts.push(Act::Open);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if button(ui, "x", "Quit", Kind::Secondary, true, true)
                .on_hover_text("Quit FoxLayers (agents stop)")
                .clicked()
            {
                acts.push(Act::Quit);
            }
            if button(ui, "gear", "", Kind::Secondary, true, true)
                .on_hover_text("Settings")
                .clicked()
            {
                acts.push(Act::Settings);
            }
        });
    });
}
