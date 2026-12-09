//! GitHub inbox (Projects → Inbox, and the 📥 toolbar button): across every repository of the
//! connected accounts — pull requests waiting for your review, your own open pull requests (CI,
//! review decision, conflicts) and issues / pull requests assigned to you. One GraphQL request
//! per account on a thread, refreshed every 5 minutes; a new review request gives a notification.

use crate::github;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense};
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Review,
    Mine,
    Assigned,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Account that sees it.
    pub login: String,
    pub section: Section,
    /// `owner/name`
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub updated: String,
    pub author: String,
    pub is_pr: bool,
    pub draft: bool,
    /// SUCCESS / FAILURE / ERROR / PENDING / EXPECTED (pull requests with checks).
    pub ci: Option<String>,
    /// APPROVED / CHANGES_REQUESTED / REVIEW_REQUIRED
    pub review: Option<String>,
    pub conflict: bool,
    pub comments: u64,
}

pub enum Event {
    /// Show it in FoxLayers (the repository is a saved project).
    Open {
        repo: String,
        number: u64,
        is_pr: bool,
    },
    /// Clone the repository first.
    Clone {
        repo: String,
    },
    SignIn,
}

#[derive(Default)]
pub struct Inbox {
    items: Vec<Item>,
    error: Option<String>,
    at: Option<Instant>,
    rx: Option<Receiver<(Vec<Item>, Vec<String>)>>,
    /// Review requests already seen (None until the first load: no notification for those).
    seen: Option<HashSet<String>>,
    filter: String,
    /// Accounts the last load covered (reload when they change).
    logins: Vec<String>,
    /// Demo data: don't load.
    frozen: bool,
}

const QUERY: &str = r#"
query($review: String!, $mine: String!, $assigned: String!) {
  review: search(query: $review, type: ISSUE, first: 40) { nodes { ...P } }
  mine: search(query: $mine, type: ISSUE, first: 40) { nodes { ...P } }
  assigned: search(query: $assigned, type: ISSUE, first: 40) { nodes { ...P ...I } }
}
fragment P on PullRequest {
  __typename number title url updatedAt isDraft reviewDecision mergeable
  author { login } repository { nameWithOwner } comments { totalCount }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
}
fragment I on Issue {
  __typename number title url updatedAt
  author { login } repository { nameWithOwner } comments { totalCount }
}
"#;

/// Items from the GraphQL `data` of one account (duplicates across sections dropped later).
fn parse(login: &str, data: &serde_json::Value) -> Vec<Item> {
    let mut out = Vec::new();
    for (key, section) in [
        ("review", Section::Review),
        ("mine", Section::Mine),
        ("assigned", Section::Assigned),
    ] {
        for n in data[key]["nodes"].as_array().into_iter().flatten() {
            let kind = n["__typename"].as_str().unwrap_or("");
            if kind != "PullRequest" && kind != "Issue" {
                continue;
            }
            let Some(number) = n["number"].as_u64() else {
                continue;
            };
            let s = |k: &str| n[k].as_str().unwrap_or("").to_string();
            out.push(Item {
                login: login.to_string(),
                section,
                repo: n["repository"]["nameWithOwner"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                number,
                title: s("title"),
                url: s("url"),
                updated: s("updatedAt"),
                author: n["author"]["login"].as_str().unwrap_or("ghost").to_string(),
                is_pr: kind == "PullRequest",
                draft: n["isDraft"].as_bool().unwrap_or(false),
                ci: n["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]
                    .as_str()
                    .map(String::from),
                review: n["reviewDecision"].as_str().map(String::from),
                conflict: n["mergeable"].as_str() == Some("CONFLICTING"),
                comments: n["comments"]["totalCount"].as_u64().unwrap_or(0),
            });
        }
    }
    out
}

/// Keep the first of each URL (review requests win over assigned), newest first per section.
fn merge(mut items: Vec<Item>) -> Vec<Item> {
    let mut seen = HashSet::new();
    items.sort_by(|a, b| {
        (a.section as u8)
            .cmp(&(b.section as u8))
            .then(b.updated.cmp(&a.updated))
    });
    items.retain(|i| seen.insert(i.url.clone()));
    items
}

impl Inbox {
    /// Load when due; returns notification lines for new review requests.
    pub fn tick(&mut self, ctx: &egui::Context, tokens: &[(String, String)]) -> Vec<String> {
        let mut notes = Vec::new();
        if self.frozen {
            return notes;
        }
        if let Some(rx) = &self.rx {
            if let Ok((items, errors)) = rx.try_recv() {
                self.rx = None;
                self.at = Some(Instant::now());
                self.error = (!errors.is_empty()).then(|| errors.join("\n"));
                if errors.is_empty() || !items.is_empty() {
                    let reviews: HashSet<String> = items
                        .iter()
                        .filter(|i| i.section == Section::Review)
                        .map(|i| i.url.clone())
                        .collect();
                    if let Some(seen) = &self.seen {
                        for i in items
                            .iter()
                            .filter(|i| i.section == Section::Review && !seen.contains(&i.url))
                        {
                            notes.push(format!(
                                "Review requested: {} ({} #{})",
                                i.title, i.repo, i.number
                            ));
                        }
                    }
                    self.seen = Some(reviews);
                    self.items = items;
                }
            }
        }
        let logins: Vec<String> = tokens.iter().map(|(l, _)| l.clone()).collect();
        if logins != self.logins {
            self.logins = logins;
            self.at = None;
            self.seen = None;
            if tokens.is_empty() {
                self.items.clear();
                self.error = None;
            }
        }
        if tokens.is_empty() || self.rx.is_some() {
            return notes;
        }
        if self.at.is_none_or(|t| t.elapsed() > REFRESH) {
            let (tx, rx) = channel();
            self.rx = Some(rx);
            let tokens = tokens.to_vec();
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let vars = serde_json::json!({
                    "review": "is:open is:pr review-requested:@me archived:false sort:updated-desc",
                    "mine": "is:open is:pr author:@me archived:false sort:updated-desc",
                    "assigned": "is:open assignee:@me archived:false sort:updated-desc",
                });
                let mut items = Vec::new();
                let mut errors = Vec::new();
                for (login, token) in tokens {
                    match github::graphql(&token, QUERY, vars.clone()) {
                        Ok(data) => items.extend(parse(&login, &data)),
                        Err(e) => errors.push(format!("{login}: {e}")),
                    }
                }
                let _ = tx.send((merge(items), errors));
                ctx2.request_repaint();
            });
        }
        if let Some(t) = self.at {
            ctx.request_repaint_after(REFRESH.saturating_sub(t.elapsed()));
        }
        notes
    }

    /// Pull requests waiting for your review (the toolbar badge).
    pub fn review_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.section == Section::Review)
            .count()
    }

    /// Everything loaded (Home's Tasks panel and review list).
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Loaded at least once (or showing demo data).
    pub fn loaded(&self) -> bool {
        self.at.is_some() || self.frozen
    }

    /// The last load's error, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn refresh(&mut self) {
        if self.rx.is_none() {
            self.at = None;
        }
    }

    /// The Inbox page. `local` says whether `owner/name` is a saved project.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        signed_in: bool,
        local: &mut dyn FnMut(&str) -> bool,
    ) -> Vec<Event> {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            self.page(ui, signed_in, local)
        })
        .inner
    }

    fn page(
        &mut self,
        ui: &mut egui::Ui,
        signed_in: bool,
        local: &mut dyn FnMut(&str) -> bool,
    ) -> Vec<Event> {
        let mut ev = Vec::new();
        let p = pal(ui);
        if !signed_in {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("📥").size(36.0));
                ui.label(
                    RichText::new("Your GitHub inbox")
                        .size(18.0)
                        .strong()
                        .color(p.text_strong),
                );
                ui.label(
                    RichText::new(
                        "Pull requests waiting for your review, your own pull requests and what's \
                         assigned to you — from every repository.",
                    )
                    .color(p.subtext),
                );
                ui.add_space(8.0);
                if theme::primary_button(ui, "Connect GitHub", true).clicked() {
                    ev.push(Event::SignIn);
                }
            });
            return ev;
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("🔍  Filter by title, repository or author")
                    .desired_width(ui.available_width() - 120.0)
                    .margin(vec2(10.0, 7.0)),
            );
            if self.rx.is_some() {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new("Loading…").color(p.faint));
            } else if ui.button("⟳ Refresh").clicked() {
                self.refresh();
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(p.red));
        }
        ui.add_space(8.0);
        let q = self.filter.trim().to_lowercase();
        let shown: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| {
                q.is_empty()
                    || i.title.to_lowercase().contains(&q)
                    || i.repo.to_lowercase().contains(&q)
                    || i.author.to_lowercase().contains(&q)
                    || format!("#{}", i.number) == q
            })
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("inbox")
            .auto_shrink(false)
            .show(ui, |ui| {
                for (section, title, empty) in [
                    (
                        Section::Review,
                        "Waiting for your review",
                        "Nothing to review. 🎉",
                    ),
                    (
                        Section::Mine,
                        "Your pull requests",
                        "No open pull requests.",
                    ),
                    (Section::Assigned, "Assigned to you", "Nothing assigned."),
                ] {
                    let list: Vec<&&Item> = shown.iter().filter(|i| i.section == section).collect();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(title.to_uppercase())
                                .small()
                                .strong()
                                .color(p.faint),
                        );
                        if !list.is_empty() {
                            ui.label(
                                RichText::new(list.len().to_string())
                                    .small()
                                    .color(p.accent_hover),
                            );
                        }
                    });
                    ui.add_space(2.0);
                    if list.is_empty() {
                        let text = if self.at.is_none() { "…" } else { empty };
                        ui.label(RichText::new(text).color(p.faint));
                    }
                    for i in list {
                        let is_local = local(&i.repo);
                        if let Some(e) = row(ui, i, is_local) {
                            ev.push(e);
                        }
                    }
                    ui.add_space(14.0);
                }
            });
        ev
    }
}

/// One item: icon, title, `repo #n · author · when`, badges; click opens it.
fn row(ui: &mut egui::Ui, i: &Item, local: bool) -> Option<Event> {
    let p = pal(ui);
    let mut out = None;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    let (icon, color) = match (i.is_pr, i.draft) {
        (true, true) => ("●", p.faint),
        (true, false) => ("●", p.green),
        (false, _) => ("◎", p.green),
    };
    let cy = rect.top() + 16.0;
    painter.text(
        pos2(rect.left() + 14.0, cy),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(12.0),
        color,
    );
    // badges from the right
    let mut x = rect.right() - 10.0;
    let badge = |text: &str, c: Color32, tip: &str, x: &mut f32| {
        let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(12.0), c);
        *x -= g.size().x;
        let r = egui::Rect::from_min_size(pos2(*x, cy - g.size().y / 2.0), g.size());
        painter.galley(r.min, g, c);
        *x -= 12.0;
        (r, tip.to_string())
    };
    let mut tips = Vec::new();
    if i.comments > 0 {
        tips.push(badge(
            &format!("💬 {}", i.comments),
            p.faint,
            "Comments",
            &mut x,
        ));
    }
    if i.conflict {
        tips.push(badge(
            "⚠ conflicts",
            p.orange,
            "This branch has conflicts with its base",
            &mut x,
        ));
    }
    match i.review.as_deref() {
        Some("APPROVED") => tips.push(badge("✔ approved", p.green, "Approved", &mut x)),
        Some("CHANGES_REQUESTED") => tips.push(badge(
            "± changes requested",
            p.red,
            "A reviewer asked for changes",
            &mut x,
        )),
        _ => {}
    }
    match i.ci.as_deref() {
        Some("SUCCESS") => tips.push(badge("✔ CI", p.green, "Checks passed", &mut x)),
        Some("FAILURE" | "ERROR") => tips.push(badge("× CI", p.red, "Checks failed", &mut x)),
        Some("PENDING" | "EXPECTED") => {
            tips.push(badge("● CI", p.yellow, "Checks running", &mut x))
        }
        _ => {}
    }
    let clip =
        egui::Rect::from_min_max(pos2(rect.left() + 28.0, rect.top()), pos2(x, rect.bottom()))
            .intersect(ui.clip_rect());
    let tp = painter.with_clip_rect(clip);
    tp.text(
        pos2(rect.left() + 28.0, cy),
        egui::Align2::LEFT_CENTER,
        &i.title,
        FontId::proportional(13.5),
        p.text_strong,
    );
    let mut sub = format!(
        "{} #{} · {} · {}",
        i.repo,
        i.number,
        i.author,
        crate::hub::ago(&i.updated)
    );
    if i.draft {
        sub.push_str(" · draft");
    }
    if !local {
        sub.push_str(" · not on this computer");
    }
    tp.text(
        pos2(rect.left() + 28.0, rect.top() + 34.0),
        egui::Align2::LEFT_CENTER,
        sub,
        FontId::proportional(11.0),
        p.faint,
    );
    let hover = resp.hover_pos();
    let tip = hover.and_then(|h| {
        tips.iter()
            .find(|(r, _)| r.contains(h))
            .map(|(_, t)| t.clone())
    });
    let resp = match tip {
        Some(t) => resp.on_hover_text(t),
        None => resp.on_hover_text(if local {
            "Open in FoxLayers"
        } else {
            "Open on GitHub (right-click to clone)"
        }),
    };
    if resp.clicked() {
        if local {
            out = Some(Event::Open {
                repo: i.repo.clone(),
                number: i.number,
                is_pr: i.is_pr,
            });
        } else {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&i.url));
        }
    }
    resp.context_menu(|ui| {
        if local && ui.button("Open in FoxLayers").clicked() {
            out = Some(Event::Open {
                repo: i.repo.clone(),
                number: i.number,
                is_pr: i.is_pr,
            });
            ui.close();
        }
        if ui.button("Open on GitHub").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&i.url));
            ui.close();
        }
        if !local && ui.button(format!("Clone {}…", i.repo)).clicked() {
            out = Some(Event::Clone {
                repo: i.repo.clone(),
            });
            ui.close();
        }
        if ui.button("Copy link").clicked() {
            ui.ctx().copy_text(i.url.clone());
            ui.close();
        }
    });
    out
}

#[cfg(debug_assertions)]
impl Inbox {
    /// `FOXGIT_DEMO=inbox`: made-up items, no network.
    pub fn demo(&mut self) {
        let now = chrono::Utc::now();
        let t = |h: i64| (now - chrono::Duration::hours(h)).to_rfc3339();
        let it = |section,
                  repo: &str,
                  n,
                  title: &str,
                  author: &str,
                  h,
                  is_pr,
                  ci: Option<&str>,
                  review: Option<&str>,
                  conflict,
                  comments| Item {
            login: "you".into(),
            section,
            repo: repo.into(),
            number: n,
            title: title.into(),
            url: format!("https://github.com/{repo}/pull/{n}"),
            updated: t(h),
            author: author.into(),
            is_pr,
            draft: false,
            ci: ci.map(String::from),
            review: review.map(String::from),
            conflict,
            comments,
        };
        self.items = vec![
            it(
                Section::Review,
                "example-org/landing-page",
                42,
                "Hero image loads lazily",
                "mali",
                1,
                true,
                Some("SUCCESS"),
                Some("REVIEW_REQUIRED"),
                false,
                3,
            ),
            it(
                Section::Review,
                "example-org/shop-api",
                118,
                "Paginate the orders endpoint",
                "krit",
                5,
                true,
                Some("PENDING"),
                None,
                false,
                0,
            ),
            it(
                Section::Mine,
                "example-org/landing-page",
                40,
                "Dark mode for the pricing table",
                "you",
                2,
                true,
                Some("FAILURE"),
                Some("CHANGES_REQUESTED"),
                false,
                5,
            ),
            it(
                Section::Mine,
                "example-org/web-app",
                7,
                "Show the currency next to prices",
                "you",
                26,
                true,
                Some("SUCCESS"),
                Some("APPROVED"),
                true,
                2,
            ),
            it(
                Section::Assigned,
                "example-org/mobile-app",
                31,
                "Crash when the cart is empty",
                "somchai",
                50,
                false,
                None,
                None,
                false,
                4,
            ),
        ];
        self.at = Some(Instant::now() + Duration::from_secs(3600));
        self.seen = Some(HashSet::new());
        self.logins = vec!["you".into()];
        self.frozen = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_merges_sections() {
        let data = serde_json::json!({
            "review": {"nodes": [
                {"__typename": "PullRequest", "number": 5, "title": "Fix", "url": "u5", "updatedAt": "2026-11-28T10:00:00Z",
                 "isDraft": false, "reviewDecision": "REVIEW_REQUIRED", "mergeable": "MERGEABLE",
                 "author": {"login": "mali"}, "repository": {"nameWithOwner": "o/r"}, "comments": {"totalCount": 2},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}}
            ]},
            "mine": {"nodes": [
                {"__typename": "PullRequest", "number": 7, "title": "Mine", "url": "u7", "updatedAt": "2026-11-27T10:00:00Z",
                 "isDraft": true, "reviewDecision": null, "mergeable": "CONFLICTING",
                 "author": null, "repository": {"nameWithOwner": "o/r"}, "comments": {"totalCount": 0},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}}
            ]},
            "assigned": {"nodes": [
                {"__typename": "Issue", "number": 9, "title": "Bug", "url": "u9", "updatedAt": "2026-11-29T10:00:00Z",
                 "author": {"login": "krit"}, "repository": {"nameWithOwner": "o/s"}, "comments": {"totalCount": 1}},
                {"__typename": "PullRequest", "number": 5, "title": "Fix", "url": "u5", "updatedAt": "2026-11-28T10:00:00Z",
                 "author": {"login": "mali"}, "repository": {"nameWithOwner": "o/r"}, "comments": {"totalCount": 2},
                 "commits": {"nodes": []}},
                {}
            ]}
        });
        let items = merge(parse("me", &data));
        assert_eq!(items.len(), 3, "the assigned copy of #5 is dropped");
        let pr5 = &items[0];
        assert_eq!(
            (pr5.section, pr5.number, pr5.ci.as_deref()),
            (Section::Review, 5, Some("FAILURE"))
        );
        assert_eq!(pr5.review.as_deref(), Some("REVIEW_REQUIRED"));
        let mine = &items[1];
        assert!(mine.draft && mine.conflict && mine.ci.is_none());
        assert_eq!(mine.author, "ghost");
        let issue = &items[2];
        assert!(!issue.is_pr && issue.section == Section::Assigned && issue.repo == "o/s");
    }
}
