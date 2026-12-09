//! Home's Tasks panel: tasks from several sources in tabs — GitHub (issues and pull requests
//! assigned to you, from the inbox), Linear (issues assigned to you) and ClickUp (its own list
//! and start bar, the same ticks as the ClickUp page). Tick rows, then ▶ One by one (one chat
//! working through them as Steps) or ⚡ Side by side (a chat each); ✨ asks an agent about one.
//!
//! A new source = a [`Source`] variant (name, how its rows are read) and its arm in [`panel`];
//! rows-based sources only fill [`Rows`] and get ticking, batch starts and Ask for free.

use super::{card, card_title, HomeData, HomeEvent};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, Rect, RichText, Sense, Stroke};
use std::path::PathBuf;

/// The sources, in tab order (the indices match the Tasks page's switch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    GitHub,
    Linear,
    ClickUp,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::GitHub, Source::Linear, Source::ClickUp];

    pub fn name(self) -> &'static str {
        match self {
            Source::GitHub => "GitHub",
            Source::Linear => "Linear",
            Source::ClickUp => "ClickUp",
        }
    }

    /// Index in the Tasks page's switch (`linear::inbox_switch`).
    pub fn page_index(self) -> usize {
        match self {
            Source::GitHub => 0,
            Source::Linear => 1,
            Source::ClickUp => 2,
        }
    }
}

/// A task handed to an agent.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// Where it runs (None = the panel's project).
    pub repo: Option<PathBuf>,
    pub title: String,
    pub prompt: String,
    /// (issue key, branch name) for the chat's branch (Linear's `branchName`).
    pub hint: Option<(String, String)>,
}

/// One task row.
#[derive(Clone, Debug)]
pub struct Row {
    /// Unique among the source's rows (for ticking).
    pub id: String,
    /// "#142", "ENG-77".
    pub key: String,
    pub title: String,
    /// Priority / kind pill.
    pub badge: Option<(String, Color32)>,
    pub state: String,
    /// The repository it belongs to, when known (GitHub: a local clone of it).
    pub repo: Option<PathBuf>,
    /// GitHub: the repository isn't on this computer (`owner/name`).
    pub missing: Option<String>,
    pub pick: Pick,
}

/// What a rows-based source has now.
pub enum Rows {
    NotConnected(&'static str),
    Loading,
    Failed(String),
    Ready(Vec<Row>),
}

impl Rows {
    pub fn count(&self) -> Option<usize> {
        match self {
            Rows::Ready(v) => Some(v.len()),
            _ => None,
        }
    }
}

/// The sources' data for this frame (built by the app).
pub struct TaskData<'a> {
    pub github: Rows,
    pub linear: Rows,
    /// ClickUp draws its own list + start bar (`ClickUp::home_panel`); true = open its page.
    pub clickup: Option<ClickUpPanel<'a>>,
}

pub type ClickUpPanel<'a> = Box<dyn FnMut(&mut egui::Ui) -> bool + 'a>;

#[derive(Default)]
pub struct TasksState {
    /// The tab shown (None = the first connected one).
    pub source: Option<Source>,
    /// Ticked rows (`Row::id`), in tick order.
    ticked: Vec<String>,
    /// Project for rows that don't name one (Linear).
    repo: Option<PathBuf>,
}

/// Rows of `source` that are ticked, in tick order.
pub fn ticked_rows<'a>(rows: &'a [Row], ticked: &[String]) -> Vec<&'a Row> {
    ticked
        .iter()
        .filter_map(|id| rows.iter().find(|r| &r.id == id))
        .collect()
}

/// The picks for a batch: every ticked row's pick, with `fallback` as the project of rows that
/// don't name one. Rows without any project are left out.
pub fn picks(rows: &[&Row], fallback: Option<&PathBuf>) -> Vec<Pick> {
    rows.iter()
        .filter_map(|r| {
            let repo = r.repo.clone().or_else(|| fallback.cloned())?;
            Some(Pick {
                repo: Some(repo),
                ..r.pick.clone()
            })
        })
        .collect()
}

pub fn panel(
    ui: &mut egui::Ui,
    st: &mut TasksState,
    d: &mut HomeData<'_>,
    out: &mut Vec<HomeEvent>,
) {
    let p = pal(ui);
    let first_connected = if !matches!(d.tasks.github, Rows::NotConnected(_)) {
        Source::GitHub
    } else if !matches!(d.tasks.linear, Rows::NotConnected(_)) {
        Source::Linear
    } else if d.clickup_connected {
        Source::ClickUp
    } else {
        Source::GitHub
    };
    let source = st.source.unwrap_or(first_connected);
    card(ui, |ui| {
        let counts = [d.tasks.github.count(), d.tasks.linear.count(), None];
        let mut picked = source;
        card_title(ui, "☑", p.accent_hover, "Tasks", None, |ui| {
            if ui
                .link(RichText::new("All").small())
                .on_hover_text("The Tasks page")
                .clicked()
            {
                out.push(HomeEvent::Tasks(source.page_index()));
            }
            ui.add_space(6.0);
            for (s, n) in Source::ALL.iter().zip(counts).rev() {
                let label = match n {
                    Some(n) => format!("{} {n}", s.name()),
                    None => s.name().to_string(),
                };
                let on = *s == source;
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).small().color(if on {
                            p.text_strong
                        } else {
                            p.subtext
                        }))
                        .fill(if on { p.surface1 } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(7.0)
                        .min_size(vec2(0.0, 22.0)),
                    )
                    .clicked()
                {
                    picked = *s;
                }
            }
        });
        if picked != source {
            st.source = Some(picked);
            st.ticked.clear();
        }
        match picked {
            Source::ClickUp => match d.tasks.clickup.as_mut() {
                Some(f) => {
                    if f(ui) {
                        out.push(HomeEvent::Tasks(Source::ClickUp.page_index()));
                    }
                }
                None => {
                    ui.label(
                        RichText::new("ClickUp isn't available.")
                            .small()
                            .color(p.faint),
                    );
                }
            },
            Source::GitHub | Source::Linear => {
                let rows = if picked == Source::GitHub {
                    &d.tasks.github
                } else {
                    &d.tasks.linear
                };
                rows_ui(ui, st, picked, rows, &d.repos, out, MAX_ROWS);
            }
        }
    });
}

const ROW_H: f32 = 28.0;
const MAX_ROWS: usize = 6;

/// A rows-based source as a list with ticks and the ▶ One by one / ⚡ Side by side bar —
/// Home's Tasks panel, and a project's Tasks page (`max_rows` rows tall, then it scrolls).
pub fn rows_panel(
    ui: &mut egui::Ui,
    st: &mut TasksState,
    source: Source,
    rows: &Rows,
    repos: &[(PathBuf, String)],
    out: &mut Vec<HomeEvent>,
    max_rows: usize,
) {
    rows_ui(ui, st, source, rows, repos, out, max_rows)
}

fn rows_ui(
    ui: &mut egui::Ui,
    st: &mut TasksState,
    source: Source,
    rows: &Rows,
    repos: &[(PathBuf, String)],
    out: &mut Vec<HomeEvent>,
    max_rows: usize,
) {
    let p = pal(ui);
    let rows = match rows {
        Rows::NotConnected(why) => {
            ui.label(RichText::new(*why).small().color(p.faint));
            let label = match source {
                Source::GitHub => "Sign in to GitHub…",
                _ => "Connect Linear…",
            };
            if ui.link(RichText::new(label).small()).clicked() {
                out.push(match source {
                    Source::GitHub => HomeEvent::SignIn,
                    s => HomeEvent::Tasks(s.page_index()),
                });
            }
            return;
        }
        Rows::Loading => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new("Loading…").small().color(p.faint));
            });
            return;
        }
        Rows::Failed(e) => {
            ui.label(RichText::new(e).small().color(p.red));
            return;
        }
        Rows::Ready(v) => v,
    };
    st.ticked.retain(|id| rows.iter().any(|r| &r.id == id));
    if rows.is_empty() {
        ui.label(
            RichText::new(match source {
                Source::GitHub => "Nothing assigned to you on GitHub.",
                _ => "No open issues assigned to you.",
            })
            .small()
            .color(p.faint),
        );
        return;
    }
    let mut toggle = None;
    // rows + the spacing show_rows puts between them
    let h = (ROW_H + ui.spacing().item_spacing.y) * rows.len().min(max_rows) as f32;
    egui::ScrollArea::vertical()
        .id_salt(("home_tasks", source.name()))
        .auto_shrink([false, true])
        .max_height(h)
        .min_scrolled_height(h)
        .show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for r in &rows[range] {
                let on = st.ticked.contains(&r.id);
                let (resp, ask) = row(ui, r, on);
                if let Some(a) = ask {
                    out.push(HomeEvent::Ask(a));
                } else if resp.clicked() && r.missing.is_none() {
                    toggle = Some(r.id.clone());
                }
            }
        });
    if let Some(id) = toggle {
        match st.ticked.iter().position(|x| *x == id) {
            Some(i) => {
                st.ticked.remove(i);
            }
            None => st.ticked.push(id),
        }
    }
    ui.add_space(6.0);
    let ticked = ticked_rows(rows, &st.ticked);
    let needs_repo = ticked.iter().any(|r| r.repo.is_none());
    if st
        .repo
        .as_ref()
        .is_none_or(|r| !repos.iter().any(|(p, _)| p == r))
    {
        st.repo = repos.first().map(|(p, _)| p.clone());
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ticked.is_empty() {
            ui.label(
                RichText::new("Tick tasks to hand them to an agent")
                    .small()
                    .color(p.faint),
            );
            return;
        }
        ui.label(
            RichText::new(format!("{} ticked →", ticked.len()))
                .small()
                .color(p.subtext),
        );
        let ok = !needs_repo || st.repo.is_some();
        let go = egui::Button::new(
            RichText::new("▶ One by one")
                .small()
                .strong()
                .color(p.on_accent),
        )
        .fill(p.accent)
        .stroke(Stroke::NONE);
        if ui
            .add_enabled(ok, go)
            .on_hover_text("One chat works through them in order (the rest wait as Steps)")
            .clicked()
        {
            out.push(HomeEvent::Batch {
                one_by_one: true,
                picks: picks(&ticked, st.repo.as_ref()),
            });
            st.ticked.clear();
        }
        if ui
            .add_enabled(
                ok,
                egui::Button::new(RichText::new("⚡ Side by side").small()),
            )
            .on_hover_text("A chat for each task, all at once")
            .clicked()
        {
            out.push(HomeEvent::Batch {
                one_by_one: false,
                picks: picks(&ticked, st.repo.as_ref()),
            });
            st.ticked.clear();
        }
        if needs_repo {
            let name = st
                .repo
                .as_ref()
                .and_then(|r| repos.iter().find(|(p, _)| p == r))
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| "no project".into());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt(("home_tasks_repo", source.name()))
                    .selected_text(RichText::new(format!("in {name}")).small())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for (path, n) in repos {
                            if ui
                                .selectable_label(st.repo.as_ref() == Some(path), n)
                                .clicked()
                            {
                                st.repo = Some(path.clone());
                            }
                        }
                    });
            });
        }
    });
}

/// One row: checkbox · key · title · badge · state, and ✨ on hover. Returns the row's
/// response and the pick when ✨ was clicked.
fn row(ui: &mut egui::Ui, r: &Row, on: bool) -> (egui::Response, Option<Pick>) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return (resp, None);
    }
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    }
    let painter = ui.painter_at(rect);
    let cy = rect.center().y;
    check(
        &painter,
        pos2(rect.left() + 12.0, cy),
        on,
        r.missing.is_some(),
        p,
    );
    // ✨ Ask an agent (on hover)
    let mut ask = None;
    let mut x = rect.right() - 6.0;
    if hovered && r.missing.is_none() {
        let b = Rect::from_center_size(pos2(x - 10.0, cy), vec2(22.0, 20.0));
        let br = ui
            .interact(
                b,
                ui.scope_id().with(("ask", r.id.as_str())),
                Sense::click(),
            )
            .on_hover_text("✨ Ask an agent — the New chat dialog with this task");
        painter.rect_filled(b, 5.0, if br.hovered() { p.surface2 } else { p.surface1 });
        painter.text(
            b.center(),
            egui::Align2::CENTER_CENTER,
            "✨",
            egui::FontId::proportional(11.0),
            p.accent_hover,
        );
        if br.clicked() {
            ask = Some(Pick {
                repo: r.repo.clone(),
                ..r.pick.clone()
            });
        }
        x = b.left() - 6.0;
    }
    let state = match &r.missing {
        Some(_) => "not cloned".to_string(),
        None => r.state.clone(),
    };
    if !state.is_empty() {
        let t = painter.text(
            pos2(x, cy),
            egui::Align2::RIGHT_CENTER,
            state,
            egui::FontId::proportional(11.0),
            p.faint,
        );
        x = t.left() - 8.0;
    }
    if let Some((b, c)) = &r.badge {
        let g = painter.layout_no_wrap(b.clone(), egui::FontId::proportional(10.5), *c);
        let w = g.size().x + 10.0;
        let pill = Rect::from_min_size(pos2(x - w, cy - 8.0), vec2(w, 16.0));
        painter.rect_filled(pill, 5.0, theme::alpha(*c, 0.16));
        painter.galley(pos2(pill.left() + 5.0, cy - g.size().y / 2.0), g, *c);
        x = pill.left() - 8.0;
    }
    let left = rect.left() + 28.0;
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{}  ", r.key),
        0.0,
        egui::TextFormat::simple(egui::FontId::monospace(10.5), p.faint),
    );
    job.append(
        &r.title,
        0.0,
        egui::TextFormat::simple(
            egui::FontId::proportional(13.0),
            if r.missing.is_some() { p.faint } else { p.text },
        ),
    );
    let g = painter.layout_job(job);
    painter
        .with_clip_rect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2((x - 4.0).max(left), rect.bottom()),
        ))
        .galley(pos2(left, cy - g.size().y / 2.0), g, p.text);
    let resp = resp.on_hover_text(if let Some(slug) = &r.missing {
        format!(
            "{} {}\n{slug} isn't on this computer — clone it to work on it here",
            r.key, r.title
        )
    } else {
        format!("{} {}\nClick to tick", r.key, r.title)
    });
    (resp, ask)
}

fn check(painter: &egui::Painter, c: egui::Pos2, on: bool, disabled: bool, p: &theme::Palette) {
    let r = Rect::from_center_size(c, vec2(14.0, 14.0));
    if on {
        painter.rect_filled(r, 3.5, p.accent);
        let s = Stroke::new(1.8, p.on_accent);
        painter.line_segment([pos2(c.x - 3.8, c.y + 0.2), pos2(c.x - 1.1, c.y + 2.9)], s);
        painter.line_segment([pos2(c.x - 1.1, c.y + 2.9), pos2(c.x + 4.0, c.y - 3.0)], s);
    } else {
        painter.rect_stroke(
            r,
            3.5,
            Stroke::new(
                1.3,
                if disabled {
                    theme::alpha(p.faint, 0.4)
                } else {
                    p.border_strong
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
}

/// The first message for a GitHub issue / pull request assigned to you.
pub fn github_prompt(repo: &str, number: u64, title: &str, url: &str, is_pr: bool) -> String {
    if is_pr {
        format!(
            "Work on pull request #{number} of {repo}: {title}\n\n{url}\n\nRead its description and review comments, make the changes it still needs, and run the tests."
        )
    } else {
        format!(
            "Resolve GitHub issue #{number}: {title}\n\n{url}\n\nRead the issue (gh issue view {number} if the GitHub CLI is available), make the change, add tests, and summarise what you did. Mention #{number} in the commit message."
        )
    }
}

/// The first message for a Linear issue (title + link; Linear's API isn't open to the agent).
pub fn linear_prompt(key: &str, title: &str, url: &str) -> String {
    format!(
        "Resolve Linear issue {key}: {title}\n\nIssue: {url}\n\nWhen you are done, summarise the change. Mention {key} in the commit message."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, repo: Option<&str>) -> Row {
        Row {
            id: id.into(),
            key: id.into(),
            title: format!("task {id}"),
            badge: None,
            state: String::new(),
            repo: repo.map(PathBuf::from),
            missing: None,
            pick: Pick {
                repo: None,
                title: format!("task {id}"),
                prompt: format!("do {id}"),
                hint: None,
            },
        }
    }

    #[test]
    fn ticked_rows_keep_the_tick_order() {
        let rows = [row("a", None), row("b", None), row("c", None)];
        let t = ticked_rows(&rows, &["c".into(), "gone".into(), "a".into()]);
        let ids: Vec<&str> = t.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            ["c", "a"],
            "tick order; rows no longer listed are skipped"
        );
    }

    #[test]
    fn picks_use_the_rows_repository_else_the_fallback() {
        let rows = [row("a", Some("/r/shop")), row("b", None)];
        let refs: Vec<&Row> = rows.iter().collect();
        let fallback = PathBuf::from("/r/web");
        let p = picks(&refs, Some(&fallback));
        assert_eq!(p[0].repo.as_deref(), Some(std::path::Path::new("/r/shop")));
        assert_eq!(p[1].repo.as_deref(), Some(std::path::Path::new("/r/web")));
        assert_eq!(p[1].prompt, "do b");
        assert_eq!(picks(&refs, None).len(), 1, "no project: left out");
    }

    #[test]
    fn prompts_name_the_task() {
        let g = github_prompt("acme/shop", 12, "Fix login", "https://x/12", false);
        assert!(g.starts_with("Resolve GitHub issue #12: Fix login"), "{g}");
        let l = linear_prompt("ENG-7", "Rate limit", "https://linear.app/x");
        assert!(l.contains("ENG-7") && l.contains("Rate limit"));
    }
}
