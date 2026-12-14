//! Search every chat: the live and merged ones of every project (`Agents::tasks`, in memory —
//! scanned when the query changes, capped) and the discarded ones (`archive.rs`, scanned on a
//! thread). The hits are the jump bar's "Chats" group (`app/chatsearch.rs`): a live chat's hit
//! opens the chat with its find bar on the query at that line ([`Agents::find_in_chat`]), a
//! discarded chat's a read-only transcript window ([`transcript_window`]) with Restore (the
//! conversation into a New chat's box — no git work) and Delete from history.
//!
//! Matching is `workbench::find`'s (case-insensitive, every kind of line); the pure parts here
//! — [`chat_hits`], [`search_archived`], [`restore_text`] — are unit-tested.

use super::archive::{self, Archived};
use super::workbench::find::{excerpt, find_text, mark_fill};
use super::{AgentKind, Agents, Line, Role};
use crate::theme;
use eframe::egui;
use egui::{vec2, CornerRadius, Margin, RichText, Stroke};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Queries shorter than this find nothing (one letter is in every chat).
pub const MIN_QUERY: usize = 2;
/// Hits at most per chat, and in all (live chats; the archive the same again).
pub const PER_CHAT: usize = 3;
pub const CAP: usize = 200;
/// Characters of an excerpt on each side of the match.
const AROUND: usize = 40;

/// Where a hit is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A chat that's still there (its id).
    Live(u64),
    /// A discarded one (its archive key).
    Archived(String),
}

/// One matching message.
#[derive(Clone, Debug)]
pub struct Hit {
    pub source: Source,
    pub repo: PathBuf,
    pub title: String,
    /// The log line, and who said it.
    pub line: usize,
    pub role: Role,
    /// The line around the match, and where the match is in it.
    pub excerpt: String,
    pub range: Range<usize>,
    /// When it was discarded (archived chats).
    pub at: Option<u64>,
}

impl Hit {
    pub fn project(&self) -> String {
        archive::project_name(&self.repo)
    }
}

/// Lines of one chat to look at for its hits, at most.
const SCAN_PER_CHAT: usize = 60;

/// Your messages first, then the agent's words, then the rest.
fn rank(r: Role) -> u8 {
    match r {
        Role::You => 0,
        Role::Agent => 1,
        Role::Info | Role::Error => 2,
        Role::Tool => 3,
    }
}

/// The lines of one chat that match `q` — (line, start, end) of the first match in each —
/// yours first, then the agent's, then the rest; at most `per_chat`.
pub fn chat_hits(log: &[Line], q: &str, per_chat: usize) -> Vec<(usize, usize, usize)> {
    let mut v: Vec<(u8, usize, usize, usize)> = Vec::new();
    for (i, l) in log.iter().enumerate() {
        if v.len() >= SCAN_PER_CHAT {
            break;
        }
        if let Some(&(s, e)) = find_text(&l.text, q, 1).first() {
            v.push((rank(l.role), i, s, e));
        }
    }
    v.sort_by_key(|x| x.0);
    v.into_iter()
        .take(per_chat)
        .map(|(_, i, s, e)| (i, s, e))
        .collect()
}

/// The hits of one chat, as [`Hit`]s.
fn hits_of(
    source: Source,
    repo: &std::path::Path,
    title: &str,
    log: &[Line],
    at: Option<u64>,
    q: &str,
    per_chat: usize,
) -> Vec<Hit> {
    chat_hits(log, q, per_chat)
        .into_iter()
        .map(|(line, s, e)| {
            let (excerpt, range) = excerpt(&log[line].text, s, e, AROUND);
            Hit {
                source: source.clone(),
                repo: repo.to_path_buf(),
                title: title.to_string(),
                line,
                role: log[line].role,
                excerpt,
                range,
                at,
            }
        })
        .collect()
}

/// Hits in discarded chats (newest first, as `entries` are), at most `cap`.
pub fn search_archived(entries: &[Archived], q: &str, per_chat: usize, cap: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    if q.chars().count() < MIN_QUERY {
        return out;
    }
    for e in entries {
        if out.len() >= cap {
            break;
        }
        let mut v = hits_of(
            Source::Archived(e.key.clone()),
            e.repo(),
            e.title(),
            e.log(),
            Some(e.at),
            q,
            per_chat,
        );
        v.truncate(cap - out.len());
        out.extend(v);
    }
    out
}

impl Agents {
    /// Hits in the chats that are there — every project's, merged ones too — newest chat
    /// first, at most `cap`.
    pub fn search_live(&self, q: &str, per_chat: usize, cap: usize) -> Vec<Hit> {
        let mut out = Vec::new();
        if q.chars().count() < MIN_QUERY {
            return out;
        }
        for t in self.tasks.iter().rev() {
            if out.len() >= cap {
                break;
            }
            let mut v = hits_of(
                Source::Live(t.id),
                &t.repo,
                &t.title,
                &t.log,
                None,
                q,
                per_chat,
            );
            v.truncate(cap - out.len());
            out.extend(v);
        }
        out
    }

    /// Open a chat's find bar on `q` (at log line `line`: the first match from there).
    pub fn find_in_chat(&mut self, id: u64, q: &str, line: Option<usize>) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.x.wb.find.show(Some(q), line);
            if t.pane == super::Pane::Terminal {
                t.pane = super::Pane::Chat;
            }
        }
    }
}

/// The jump bar's chat search: the query it ran for and its hits (not saved).
#[derive(Default)]
pub struct Search {
    query: String,
    live: Vec<Hit>,
    archived: Vec<Hit>,
    /// The archive's generation searched for this query (None = not yet).
    searched: Option<u64>,
    rx: Option<Receiver<(String, Vec<Hit>)>>,
    /// A discarded chat shown (its transcript window).
    pub transcript: Option<Transcript>,
}

impl Search {
    /// The jump bar's query this frame: search again when it changed (the archive on a
    /// thread). True when the hits changed.
    pub fn update(&mut self, a: &Agents, q: &str, ctx: &egui::Context) -> bool {
        let q = q.trim();
        let mut changed = false;
        if q != self.query {
            self.query = q.to_string();
            self.live = a.search_live(q, PER_CHAT, CAP);
            self.archived.clear();
            self.searched = None;
            self.rx = None;
            changed = true;
        }
        if q.chars().count() < MIN_QUERY {
            return changed;
        }
        if let (Some(entries), gen) = archive::entries(ctx) {
            if self.searched != Some(gen) {
                self.searched = Some(gen);
                let (tx, rx) = channel();
                let (q, ctx) = (q.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    let hits = search_archived(&entries, &q, PER_CHAT, CAP);
                    if tx.send((q, hits)).is_ok() {
                        ctx.request_repaint();
                    }
                });
                self.rx = Some(rx);
            }
        }
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok((rq, hits)) => {
                    if rq == self.query {
                        self.archived = hits;
                        changed = true;
                    }
                    self.rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.rx = None,
            }
        }
        changed
    }

    /// Live chats' hits, then discarded ones'.
    pub fn hits(&self) -> impl Iterator<Item = &Hit> {
        self.live.iter().chain(self.archived.iter())
    }

    /// The jump bar closed: forget the query (the transcript window stays).
    pub fn reset(&mut self) {
        if !self.query.is_empty() || self.rx.is_some() {
            self.query.clear();
            self.live.clear();
            self.archived.clear();
            self.searched = None;
            self.rx = None;
        }
    }

    /// Show a discarded chat (at log line `line`, `q` marked).
    pub fn open_transcript(&mut self, key: &str, line: usize, q: &str) {
        self.transcript = Some(Transcript {
            entry: archive::get(key),
            query: q.to_string(),
            line,
            scrolled: false,
            confirm: false,
        });
    }
}

/// The text Restore puts into a New chat's message box: the conversation (your messages and
/// the agent's answers, not its tool calls), at most about `limit` characters — the first
/// message always, then as many of the last ones as fit.
pub fn restore_text(title: &str, agent: &str, log: &[Line], limit: usize) -> String {
    let said: Vec<String> = log
        .iter()
        .filter(|l| matches!(l.role, Role::You | Role::Agent) && !l.text.trim().is_empty())
        .map(|l| {
            let who = if l.role == Role::You { "You" } else { agent };
            format!("**{who}:** {}", l.text.trim())
        })
        .collect();
    let head =
        format!("Carry on from an earlier chat, “{title}”. Here's what was said:\n\n---\n\n");
    let tail = "\n\n---\n\n";
    let mut kept: Vec<&str> = Vec::new();
    let mut room = limit.saturating_sub(head.len() + tail.len());
    let first = said.first();
    if let Some(f) = first {
        room = room.saturating_sub(f.len());
    }
    let mut left_out = 0;
    for s in said.iter().skip(1).rev() {
        if s.len() + 2 <= room && left_out == 0 {
            room -= s.len() + 2;
            kept.push(s);
        } else {
            left_out += 1;
        }
    }
    kept.reverse();
    let mut body: Vec<String> = first.cloned().into_iter().collect();
    if left_out > 0 {
        body.push(format!(
            "*({} left out)*",
            super::workbench::model::plural(left_out, "earlier message")
        ));
    }
    body.extend(kept.into_iter().map(String::from));
    format!("{head}{}{tail}", body.join("\n\n"))
}

/// A discarded chat's window: read-only, with Restore and Delete from history.
pub struct Transcript {
    entry: Option<Archived>,
    query: String,
    line: usize,
    scrolled: bool,
    /// Delete from history was clicked once: it asks.
    confirm: bool,
}

/// What the transcript window asks the app for.
pub enum TranscriptOut {
    /// The conversation into the project's New chat page.
    Restore { repo: PathBuf, text: String },
    /// It was deleted from the history (its title).
    Deleted(String),
}

/// "11 Dec 2026, 14:02".
fn date_text(at: u64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(at as i64, 0)
        .single()
        .map(|t| t.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// Draw the open transcript window (if any).
pub fn transcript_window(
    ctx: &egui::Context,
    slot: &mut Option<Transcript>,
) -> Option<TranscriptOut> {
    let tr = slot.as_mut()?;
    let mut open = true;
    let mut out = None;
    let screen = ctx.content_rect();
    let title = tr
        .entry
        .as_ref()
        .map(|e| e.title().to_string())
        .unwrap_or_else(|| "Discarded chat".into());
    egui::Window::new(RichText::new(crate::agents::first_line(&title, 70)))
        .id(egui::Id::unique("chat_transcript"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(720.0_f32.min(screen.width() - 60.0))
        .default_height((screen.height() * 0.78).max(320.0))
        .default_pos(screen.center_top() + vec2(-360.0, 60.0))
        .show(ctx, |ui| {
            let p = theme::pal(ui);
            let lk = super::workbench::look(p);
            let Some(e) = tr.entry.clone() else {
                ui.label(RichText::new("This chat is no longer in the history.").color(p.faint));
                return;
            };
            // what it was, then Restore / Delete
            let mut facts = vec![e.kind().name().to_string(), e.project()];
            if !e.branch().is_empty() {
                facts.push(format!("{} {}", theme::BRANCH, e.branch()));
            }
            facts.push(format!("discarded {}", date_text(e.at)));
            ui.label(
                RichText::new(facts.join("  ·  "))
                    .size(12.0)
                    .color(p.subtext),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if crate::look::button(
                    ui,
                    "chat",
                    "Restore",
                    crate::look::Kind::Primary,
                    true,
                    true,
                )
                .on_hover_text(
                    "Start a new chat in this project with this conversation in its message box",
                )
                .clicked()
                {
                    out = Some(TranscriptOut::Restore {
                        repo: e.repo().to_path_buf(),
                        text: restore_text(e.title(), e.kind().name(), e.log(), 16_000),
                    });
                }
                let label = if tr.confirm {
                    "Delete it for good"
                } else {
                    "Delete from history"
                };
                let r =
                    crate::look::button(ui, "x", label, crate::look::Kind::Secondary, true, true)
                        .on_hover_text("Search won't find it any more");
                if r.clicked() {
                    if tr.confirm {
                        archive::delete(&e.key);
                        out = Some(TranscriptOut::Deleted(e.title().to_string()));
                    } else {
                        tr.confirm = true;
                    }
                }
                if tr.confirm {
                    ui.label(
                        RichText::new("Click again to delete it.")
                            .size(12.0)
                            .color(p.red),
                    );
                }
            });
            ui.add_space(8.0);
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    let mut k = 0;
                    let log = e.log();
                    while k < log.len() {
                        // tool calls in a row: one small block
                        let end = if log[k].role == Role::Tool {
                            log[k..]
                                .iter()
                                .position(|l| l.role != Role::Tool)
                                .map_or(log.len(), |n| k + n)
                        } else {
                            k + 1
                        };
                        let hit =
                            (k..end).any(|i| !find_text(&log[i].text, &tr.query, 1).is_empty());
                        let current = (k..end).contains(&tr.line);
                        let bg = ui.painter().add(egui::Shape::Noop);
                        let r = ui
                            .scope(|ui| transcript_row(ui, &lk, e.kind(), &log[k..end]))
                            .response;
                        if hit {
                            ui.painter().set(
                                bg,
                                egui::Shape::rect_filled(
                                    r.rect.expand2(vec2(6.0, 3.0)),
                                    6.0,
                                    mark_fill(p, current),
                                ),
                            );
                        }
                        if current && !tr.scrolled {
                            ui.scroll_to_rect(r.rect, Some(egui::Align::Center));
                            tr.scrolled = true;
                        }
                        k = end;
                    }
                });
        });
    if !open {
        *slot = None;
    }
    if out.is_some() {
        *slot = None;
    }
    out
}

/// One row of a transcript: your message as a bubble, the agent's answer as Markdown, tool
/// calls as small lines, info / errors as notes.
fn transcript_row(ui: &mut egui::Ui, lk: &super::workbench::Look, kind: AgentKind, lines: &[Line]) {
    let p = lk.p;
    let l = &lines[0];
    match l.role {
        Role::You => {
            let avail = ui.available_width();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                egui::Frame::new()
                    .fill(lk.you_fill)
                    .stroke(Stroke::new(1.0, lk.you_line))
                    .corner_radius(CornerRadius {
                        nw: 12,
                        ne: 12,
                        sw: 12,
                        se: 4,
                    })
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(avail * 0.8);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("You").size(10.5).color(p.faint));
                            ui.add(
                                egui::Label::new(RichText::new(&l.text).color(p.text_strong))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                    });
            });
        }
        Role::Agent => {
            ui.label(RichText::new(kind.name()).size(11.0).color(p.faint));
            ui.add_space(-6.0);
            crate::markdown::show_with(ui, &l.text, crate::markdown::Style::CHAT);
        }
        Role::Tool => {
            egui::Frame::new()
                .fill(lk.panel)
                .stroke(Stroke::new(1.0, lk.line))
                .corner_radius(8.0)
                .inner_margin(Margin::symmetric(9, 5))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for l in lines {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("⚙ {}", l.text))
                                    .monospace()
                                    .size(11.5)
                                    .color(p.subtext),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        }
        Role::Info => {
            ui.add(egui::Label::new(RichText::new(&l.text).size(11.5).color(p.faint)).wrap());
        }
        Role::Error => {
            ui.add(
                egui::Label::new(RichText::new(format!("⚠ {}", l.text)).color(p.red))
                    .wrap()
                    .selectable(true),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(lines: &[(Role, &str)]) -> Vec<Line> {
        lines
            .iter()
            .map(|(r, t)| Line::new(*r, t.to_string()))
            .collect()
    }

    fn archived(key: &str, at: u64, title: &str, lines: &[(Role, &str)]) -> Archived {
        let task: crate::agents::SavedTask = serde_json::from_value(serde_json::json!({
            "id": 1, "kind": "Claude", "title": title, "repo": "/p/shop-api", "worktree": "/w",
            "branch": "agent/x", "base": "main", "run_commands": true, "status": "Idle",
            "session": null, "log": log(lines)
        }))
        .unwrap();
        Archived {
            key: key.into(),
            at,
            task,
        }
    }

    #[test]
    fn a_chats_hits_put_your_words_first() {
        let l = log(&[
            (Role::Tool, "Read src/orders.rs"),
            (Role::Agent, "The orders handler loads everything"),
            (Role::Info, "orders: 2 files"),
            (Role::You, "Page the ORDERS list"),
            (Role::Agent, "Done — orders are paged"),
        ]);
        let h = chat_hits(&l, "orders", 3);
        assert_eq!(
            h.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec![3, 1, 4],
            "yours, then the agent's in order"
        );
        assert_eq!(&l[3].text[h[0].1..h[0].2], "ORDERS");
        assert_eq!(chat_hits(&l, "orders", 10).len(), 5);
        assert!(chat_hits(&l, "invoices", 3).is_empty());
    }

    #[test]
    fn archived_chats_are_searched_newest_first_and_capped() {
        let entries = vec![
            archived(
                "2-200",
                200,
                "Speed up orders",
                &[
                    (Role::You, "orders are slow"),
                    (Role::Agent, "paged the orders"),
                ],
            ),
            archived(
                "1-100",
                100,
                "Old one",
                &[(Role::You, "fix the orders total")],
            ),
            archived("3-50", 50, "Unrelated", &[(Role::You, "rename the button")]),
        ];
        let hits = search_archived(&entries, "orders", 3, 200);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].source, Source::Archived("2-200".into()));
        assert_eq!(hits[0].title, "Speed up orders");
        assert_eq!(hits[0].project(), "shop-api");
        assert_eq!(hits[0].at, Some(200));
        assert_eq!(&hits[0].excerpt[hits[0].range.clone()], "orders");
        assert_eq!(hits[2].source, Source::Archived("1-100".into()));
        assert_eq!(search_archived(&entries, "orders", 3, 2).len(), 2, "capped");
        assert_eq!(
            search_archived(&entries, "orders", 1, 200).len(),
            2,
            "one a chat"
        );
        assert!(
            search_archived(&entries, "o", 3, 200).is_empty(),
            "too short"
        );
    }

    /// The transcript window draws (Markdown, bubbles, tool blocks) and scrolls to the hit; a
    /// chat that's gone from the history says so.
    #[test]
    fn the_transcript_window_draws_and_scrolls_to_the_hit() {
        let ctx = egui::Context::default();
        let mut lines: Vec<(Role, String)> = vec![(Role::You, "Speed up the orders page".into())];
        for k in 0..60 {
            lines.push((Role::Agent, format!("**Step {k}** — nothing to see")));
        }
        lines.push((Role::Tool, "Read src/orders.rs".into()));
        lines.push((Role::Tool, "Run the tests".into()));
        lines.push((Role::Error, "boom".into()));
        lines.push((Role::Agent, "The orders page pages now.".into()));
        let refs: Vec<(Role, &str)> = lines.iter().map(|(r, t)| (*r, t.as_str())).collect();
        let e = archived("1-100", 100, "Speed up orders", &refs);
        let mut slot = Some(Transcript {
            entry: Some(e),
            query: "orders".into(),
            line: 64,
            scrolled: false,
            confirm: false,
        });
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1200.0, 800.0),
                )),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                assert!(transcript_window(ui.ctx(), &mut slot).is_none());
            });
            out.drop_without_applying_deltas();
        }
        assert!(
            slot.as_ref().is_some_and(|t| t.scrolled),
            "scrolled to the hit"
        );
        slot.as_mut().unwrap().entry = None;
        let out = ctx.run_ui(Default::default(), |ui| {
            assert!(transcript_window(ui.ctx(), &mut slot).is_none());
        });
        out.drop_without_applying_deltas();
        assert!(slot.is_some());
    }

    #[test]
    fn restore_text_keeps_the_first_and_the_last_messages() {
        let l = log(&[
            (Role::You, "Speed up the orders page"),
            (Role::Tool, "Read src/orders.rs"),
            (Role::Agent, "It loads every order at once."),
            (Role::You, "Page them"),
            (Role::Agent, "Done — 50 a page."),
        ]);
        let t = restore_text("Speed up orders", "Claude Code", &l, 10_000);
        assert!(t.contains("“Speed up orders”"));
        assert!(t.contains("**You:** Speed up the orders page"));
        assert!(t.contains("**Claude Code:** Done — 50 a page."));
        assert!(!t.contains("Read src/orders.rs"), "no tool calls");
        assert!(!t.contains("left out"));
        // too long: the first and the last ones, the middle left out
        let t = restore_text("Speed up orders", "Claude Code", &l, 170);
        assert!(t.contains("Speed up the orders page"), "{t}");
        assert!(t.contains("Done — 50 a page."), "{t}");
        assert!(t.contains("left out"), "{t}");
        assert!(!t.contains("It loads every order"), "{t}");
    }

    #[test]
    fn live_chats_are_found_and_open_their_find_bar() {
        let ctx = egui::Context::default();
        let saved: Vec<crate::agents::SavedTask> = serde_json::from_value(serde_json::json!([
            {"id": 1, "kind": "Claude", "title": "Orders tests", "repo": "/p/shop", "worktree": "/nonexistent/w1",
             "branch": "agent/a", "base": "main", "run_commands": true, "status": "Merged", "session": null,
             "log": [{"role": "You", "text": "Write tests for the orders API"}]},
            {"id": 2, "kind": "Codex", "title": "Checkout", "repo": "/p/web", "worktree": "/nonexistent/w2",
             "branch": "agent/b", "base": "main", "run_commands": true, "status": "Idle", "session": null,
             "log": [{"role": "You", "text": "Fix checkout"}, {"role": "Agent", "text": "orders and checkout share a total"}]}
        ]))
        .unwrap();
        let mut a = Agents::new(
            &ctx,
            saved,
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        let hits = a.search_live("orders", 3, 200);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].source, Source::Live(2), "newest chat first");
        assert_eq!(hits[1].source, Source::Live(1), "merged chats too");
        a.find_in_chat(2, "orders", Some(1));
        let t = a.tasks.iter().find(|t| t.id == 2).unwrap();
        assert!(t.x.wb.find.open && t.x.wb.find.query == "orders");
        // the jump bar's search: live hits at once, the (empty, in tests) archive after
        let mut s = Search::default();
        assert!(s.update(&a, "orders", &ctx));
        assert_eq!(s.hits().count(), 2);
        assert!(!s.update(&a, "orders", &ctx) || s.hits().count() == 2);
        assert!(s.update(&a, "o", &ctx));
        assert_eq!(s.hits().count(), 0, "too short");
        s.reset();
    }
}
