//! Home's right column: the agent CLIs (ready / busy, their plan window, usage of the last
//! 24 h), automations, recent CI and the pull requests waiting for your review.

use super::{
    card_head, empty_note, line_job, row_hover, row_rule, text_link, window_name, HomeData,
    HomeEvent, GAP, ROW_H,
};
use crate::agents::overview::{Group, Ws};
use crate::agents::AgentKind;
use crate::look;
use crate::theme::{self, pal};
use crate::usage;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Id, Rect, RichText, Sense};

pub(super) fn side(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    agents_card(ui, d, out);
    ui.add_space(GAP);
    autos_card(ui, d, out);
    ui.add_space(GAP);
    ci_card(ui, d, out);
    ui.add_space(GAP);
    reviews_card(ui, d, out);
}

/// The usage family of an agent CLI (plan limits are only known for these).
const FAMILIES: [(AgentKind, usage::Family, &str); 2] = [
    (AgentKind::Claude, usage::Family::Claude, "bot"),
    (AgentKind::Codex, usage::Family::Codex, "code"),
];

/// The line under an agent's name: its chats, its plan window. Returns (line, busy).
pub fn agent_line(kind: AgentKind, ws: &[Ws], snap: &[usage::Status], now: i64) -> (String, bool) {
    let running = ws
        .iter()
        .filter(|w| w.kind == kind && w.group == Group::Working)
        .count();
    let needs = ws
        .iter()
        .filter(|w| w.kind == kind && w.group == Group::NeedsYou)
        .count();
    let mut parts: Vec<String> = Vec::new();
    match running {
        0 => {}
        1 => parts.push("1 chat running".into()),
        n => parts.push(format!("{n} chats running")),
    }
    match needs {
        0 => {}
        1 => parts.push("1 needs you".into()),
        n => parts.push(format!("{n} need you")),
    }
    let fam = FAMILIES.iter().find(|f| f.0 == kind).map(|f| f.1);
    if let Some(st) = fam.and_then(|f| {
        snap.iter()
            .find(|s| s.fam == Some(f) && s.profile.is_none())
    }) {
        let w = st.window("5h", now).or_else(|| st.worst(now));
        let plan = st.plan.as_ref().filter(|p| !p.is_empty());
        match (w, &st.block) {
            (Some(w), _) => {
                let mut s = format!("{:.0}% of the {}", w.used, window_name(&w.label));
                if let Some(plan) = plan {
                    s = format!("{plan} plan · {s}");
                }
                parts.push(s);
            }
            (None, Some(b)) => parts.push(format!(
                "{} tokens this 5-hour block",
                usage::short(b.use_.tokens.total())
            )),
            (None, None) => {
                if let Some(plan) = plan {
                    parts.push(format!("{plan} plan"));
                }
            }
        }
    }
    if parts.is_empty() {
        parts.push("installed on this computer".into());
    }
    (parts.join(" · "), running > 0)
}

fn agents_card(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    let now = usage::now();
    look::card(ui, |ui| {
        card_head(ui, "AI agents", |ui| {
            if look::link(ui, "Manage")
                .on_hover_text("Settings: agent profiles, custom agents, snippets")
                .clicked()
            {
                out.push(HomeEvent::Settings);
            }
        });
        let installed: Vec<AgentKind> = d
            .installed
            .iter()
            .filter(|(_, ok)| *ok)
            .map(|(k, _)| *k)
            .collect();
        if installed.is_empty() {
            empty_note(
                ui,
                "No agent CLI found on this computer — install Claude Code, Codex or another agent CLI.",
            );
        }
        for (k, kind) in installed.iter().enumerate() {
            if k > 0 {
                row_rule(ui);
            }
            let (line, busy) = agent_line(*kind, d.ws, d.usage, now);
            let icon = FAMILIES
                .iter()
                .find(|f| f.0 == *kind)
                .map_or("term", |f| f.2);
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let tile =
                Rect::from_center_size(pos2(rect.left() + 38.0, rect.center().y), vec2(36.0, 36.0));
            look::paint_icon_tile(ui, tile, icon, p.accent);
            let area = Rect::from_min_max(
                pos2(tile.right() + 14.0, rect.top()),
                pos2(rect.right() - 20.0, rect.bottom()),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(area)
                    .layout(egui::Layout::right_to_left(egui::Align::Center))
                    .id_salt(("home_agent", kind.name())),
            );
            if d.signed_out.contains(kind) {
                let chip = look::chip(&mut child, "Sign in", p.orange)
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{} isn't signed in on this computer — click to sign in",
                        kind.name()
                    ));
                if chip.clicked() {
                    out.push(HomeEvent::AgentSignIn(*kind));
                }
            } else {
                let chip = if busy {
                    look::chip(&mut child, "Busy", p.blue)
                } else {
                    look::chip(&mut child, "Ready", p.green)
                };
                chip.on_hover_text(&line);
            }
            let max_w = child.min_rect().left() - 12.0 - area.left();
            let name = line_job(ui, kind.name(), 13.5, theme::SEMIBOLD, p.text_strong, max_w);
            let meta = line_job(ui, &line, 12.0, 400.0, p.faint, max_w);
            let cy = rect.center().y;
            let th = name.size().y;
            ui.painter()
                .galley(pos2(area.left(), cy - th - 1.0), name, p.text_strong);
            ui.painter()
                .galley(pos2(area.left(), cy + 3.0), meta, p.faint);
        }
        // last 24 h + the usage window
        let today = d
            .usage
            .iter()
            .find(|s| s.fam == Some(usage::Family::Claude) && s.profile.is_none())
            .map(|s| s.today.clone())
            .filter(|t| t.messages > 0);
        row_rule(ui);
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 20,
                right: 16,
                top: 8,
                bottom: 8,
            })
            .show(ui, |ui| {
                let text = match &today {
                    Some(t) => format!(
                        "Last 24 h: {} messages · ≈ ${:.2} at API prices",
                        t.messages, t.cost
                    ),
                    None => "Plan limits and costs, read from local files".into(),
                };
                // the link first (right), the text in what's left
                let w = ui.available_width();
                let rtl = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(vec2(w, 26.0), rtl, |ui| {
                    if look::link(ui, "Usage")
                        .on_hover_text("Every plan window, profile and cost")
                        .clicked()
                    {
                        out.push(HomeEvent::Usage);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&text).size(12.0).color(p.faint))
                                .truncate(),
                        )
                        .on_hover_text(&text);
                    });
                });
            });
    });
}

/// A clickable row of a side card: icon, text, a note on the right.
fn side_row(
    ui: &mut egui::Ui,
    id: Id,
    icon: (&str, Color32),
    left: &str,
    right: &str,
    right_color: Color32,
    last: bool,
) -> egui::Response {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    if resp.hovered() {
        row_hover(ui, rect, last);
    }
    let cy = rect.center().y;
    crate::icons::paint(
        ui.painter(),
        icon.0,
        pos2(rect.left() + 28.0, cy),
        16.0,
        icon.1,
    );
    let rg =
        ui.painter()
            .layout_no_wrap(right.to_string(), FontId::proportional(12.0), right_color);
    let rw = rg.size().x;
    ui.painter().galley(
        pos2(rect.right() - 20.0 - rw, cy - rg.size().y / 2.0),
        rg,
        right_color,
    );
    let x = rect.left() + 48.0;
    let g = line_job(
        ui,
        left,
        13.0,
        theme::MEDIUM,
        p.text,
        rect.right() - 20.0 - rw - 12.0 - x,
    );
    ui.painter()
        .galley(pos2(x, cy - g.size().y / 2.0), g, p.text);
    resp.on_hover_text(left)
}

fn autos_card(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    look::card(ui, |ui| {
        card_head(ui, "Automations", |ui| {
            if look::link(ui, "Open").clicked() {
                out.push(HomeEvent::Automations);
            }
        });
        if d.autos.is_empty() {
            empty_note(
                ui,
                "No scheduled runs — e.g. “bump dependencies every night”.",
            );
        }
        let n = d.autos.len().min(4);
        for (k, a) in d.autos.iter().take(4).enumerate() {
            if k > 0 {
                row_rule(ui);
            }
            let c = if a.running { p.accent } else { p.faint };
            if side_row(
                ui,
                Id::unique(("home_auto", k)),
                ("timer", c),
                &a.name,
                &a.when,
                c,
                k + 1 == n,
            )
            .clicked()
            {
                out.push(HomeEvent::Automations);
            }
        }
    });
}

fn ci_card(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    look::card(ui, |ui| {
        card_head(ui, "Recent CI", |_| {});
        if d.ci.is_empty() {
            empty_note(
                ui,
                if d.signed_in {
                    "No checks yet — CI of your pushes shows up here."
                } else {
                    "Sign in to GitHub to see CI of your projects."
                },
            );
        }
        let n = d.ci.len().min(5);
        for (k, c) in d.ci.iter().take(5).enumerate() {
            if k > 0 {
                row_rule(ui);
            }
            let (icon, col, word) = c.ci.look(p);
            if side_row(
                ui,
                Id::unique(("home_ci", k)),
                (icon, col),
                &c.text,
                word,
                col,
                k + 1 == n,
            )
            .clicked()
            {
                out.push(HomeEvent::OpenProject(c.repo.clone()));
            }
        }
    });
}

fn reviews_card(ui: &mut egui::Ui, d: &HomeData<'_>, out: &mut Vec<HomeEvent>) {
    let p = pal(ui);
    look::card(ui, |ui| {
        card_head(ui, "Waiting for your review", |ui| {
            if !d.reviews.is_empty() {
                ui.label(
                    RichText::new(d.reviews.len().to_string())
                        .size(12.5)
                        .color(p.faint),
                );
            }
        });
        if !d.signed_in {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Connect GitHub to see review requests.")
                            .size(12.5)
                            .color(p.faint),
                    );
                    ui.add_space(4.0);
                    if text_link(ui, "Sign in").clicked() {
                        out.push(HomeEvent::SignIn);
                    }
                });
        } else if d.reviews.is_empty() {
            empty_note(ui, "No review requests.");
        }
        let n = d.reviews.len().min(5);
        for (k, r) in d.reviews.iter().take(5).enumerate() {
            if k > 0 {
                row_rule(ui);
            }
            let name = r.repo.rsplit('/').next().unwrap_or(&r.repo);
            if side_row(
                ui,
                Id::unique(("home_review", k)),
                ("pr", p.accent),
                &format!("#{} {}", r.number, r.title),
                name,
                p.faint,
                k + 1 == n,
            )
            .clicked()
            {
                out.push(HomeEvent::OpenItem {
                    repo: r.repo.clone(),
                    number: r.number,
                    is_pr: true,
                });
            }
        }
    });
}
