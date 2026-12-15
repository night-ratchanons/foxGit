//! Find in a chat (⌘F, Ctrl+F elsewhere): a bar at the top of the conversation — the query,
//! "3 of 12", ↑ / ↓ (⇧Enter / Enter), × (Esc). Case-insensitive over every log line: your
//! messages, the agent's answers, tool lines, info lines. Rows with a match are tinted, the
//! current one more; the current one scrolls into view and unfolds when it's folded (an
//! activity row, a long message). Under the field, the current match in its words.
//!
//! The pure parts — [`find_text`], [`find_log`], [`excerpt`], [`step`], [`first_at`] — are
//! unit-tested; the global chat search (`agents::chatsearch`) uses them too.

use super::model::{self, Row};
use super::Look;
use crate::agents::{Line, Pane, Role, Task};
use crate::theme;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Sense, Stroke};
use std::collections::HashSet;
use std::ops::Range;

/// Matches counted at most ("1 of 2000+").
pub const MAX_MATCHES: usize = 2000;

/// One occurrence of the query: its log line and its byte range in that line's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// `text` in lower case, and for every byte of it the byte of `text` it came from (one more
/// entry at the end = `text.len()`), so ranges found in the lower-case text map back.
fn lowered(text: &str) -> (String, Vec<usize>) {
    let mut low = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    for (i, c) in text.char_indices() {
        for lc in c.to_lowercase() {
            let before = low.len();
            low.push(lc);
            map.resize(map.len() + (low.len() - before), i);
        }
    }
    map.push(text.len());
    (low, map)
}

/// Case-insensitive, non-overlapping occurrences of `q` in `text` as byte ranges of `text`
/// (at most `cap`). An empty query finds nothing.
pub fn find_text(text: &str, q: &str, cap: usize) -> Vec<(usize, usize)> {
    let ql = q.to_lowercase();
    if ql.is_empty() || cap == 0 {
        return Vec::new();
    }
    if text.is_ascii() && ql.is_ascii() {
        // the same bytes, lower-cased: positions don't move
        let low = text.to_ascii_lowercase();
        return low
            .match_indices(&ql)
            .take(cap)
            .map(|(s, m)| (s, s + m.len()))
            .collect();
    }
    let (low, map) = lowered(text);
    low.match_indices(&ql)
        .map(|(s, m)| (map[s], map[s + m.len()]))
        .filter(|(s, e)| s < e)
        .take(cap)
        .collect()
}

/// Every occurrence of `q` in the chat's lines, in order (at most `cap`).
pub fn find_log(log: &[Line], q: &str, cap: usize) -> Vec<Match> {
    let mut out = Vec::new();
    for (line, l) in log.iter().enumerate() {
        if out.len() >= cap {
            break;
        }
        for (start, end) in find_text(&l.text, q, cap - out.len()) {
            out.push(Match { line, start, end });
        }
    }
    out
}

/// The next (or previous) of `n` matches after `cur`, going round at the ends.
pub fn step(cur: usize, n: usize, forward: bool) -> usize {
    match (n, forward) {
        (0, _) => 0,
        (_, true) => (cur + 1) % n,
        (_, false) => (cur + n - 1) % n,
    }
}

/// The first match on or after log line `line` (the last one when none is).
pub fn first_at(matches: &[Match], line: usize) -> usize {
    matches
        .iter()
        .position(|m| m.line >= line)
        .unwrap_or(matches.len().saturating_sub(1))
}

/// Runs of whitespace (newlines too) as one space.
fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if !c.is_whitespace() {
            out.push(c);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    out
}

/// One line around `text[start..end]`: about `around` characters on each side, whitespace
/// squashed, "…" where it was cut; and where the match is in it (bytes).
pub fn excerpt(text: &str, start: usize, end: usize, around: usize) -> (String, Range<usize>) {
    let (start, end) = (start.min(text.len()), end.min(text.len()));
    let before_raw: String = {
        let v: Vec<char> = text[..start].chars().rev().take(around * 2).collect();
        v.into_iter().rev().collect()
    };
    let before_sq = squash(&before_raw);
    let n = before_sq.chars().count();
    let mut before: String = before_sq.chars().skip(n.saturating_sub(around)).collect();
    if n > around || text[..start].chars().count() > before_raw.chars().count() {
        before = format!("…{}", before.trim_start());
    } else {
        before = before.trim_start().to_string();
    }
    let mid = squash(&text[start..end]);
    let after_raw: String = text[end..].chars().take(around * 2).collect();
    let after_sq = squash(&after_raw);
    let mut after: String = after_sq.chars().take(around).collect();
    if after_sq.chars().count() > around || text[end..].chars().count() > around * 2 {
        after = format!("{}…", after.trim_end());
    } else {
        after = after.trim_end().to_string();
    }
    let range = before.len()..before.len() + mid.len();
    (format!("{before}{mid}{after}"), range)
}

/// "3 of 12", "1 of 2000+", "No matches".
pub fn count_text(cur: usize, n: usize) -> String {
    match n {
        0 => "No matches".into(),
        n if n > MAX_MATCHES => format!("{} of {MAX_MATCHES}+", cur + 1),
        n => format!("{} of {n}", cur + 1),
    }
}

/// The find bar of one chat (`ChatState::find`, not saved).
#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub query: String,
    /// Index of the current match in `matches`.
    current: usize,
    matches: Vec<Match>,
    /// What `matches` was found for: (query, log length, its last line's length).
    key: Option<(String, usize, usize)>,
    /// Put the keyboard in the field (its text selected) next frame.
    focus: bool,
    /// Frames left to scroll the current match's row into view (a folded row that opens is
    /// measured again the frame after).
    scroll: u8,
    /// Make the first match on / after this log line the current one (a hit of the global
    /// search, opened here).
    at_line: Option<usize>,
}

impl FindState {
    /// Open the bar (on `query` when given; at log line `line` when given).
    pub fn show(&mut self, query: Option<&str>, line: Option<usize>) {
        self.open = true;
        if let Some(q) = query {
            self.query = q.to_string();
        }
        self.at_line = line;
        self.focus = true;
        self.key = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.matches.clear();
        self.key = None;
        self.at_line = None;
        self.scroll = 0;
    }

    /// The current match.
    pub fn current(&self) -> Option<Match> {
        self.matches.get(self.current).copied()
    }

    /// Find again when the query or the log changed. True when the current match is another
    /// one (it's revealed and scrolled to).
    fn refresh(&mut self, log: &[Line]) -> bool {
        let key = (
            self.query.clone(),
            log.len(),
            log.last().map_or(0, |l| l.text.len()),
        );
        if self.key.as_ref() == Some(&key) {
            return false;
        }
        let same_query = self.key.as_ref().is_some_and(|k| k.0 == key.0);
        let old = self.current();
        self.matches = if self.query.trim().is_empty() {
            Vec::new()
        } else {
            find_log(log, &self.query, MAX_MATCHES + 1)
        };
        self.key = Some(key);
        let n = self.matches.len();
        self.current = if let Some(line) = self.at_line.take() {
            first_at(&self.matches, line)
        } else if let (true, Some(o)) = (same_query, old) {
            // new lines came in: stay on the same one
            self.matches
                .iter()
                .position(|m| *m == o)
                .unwrap_or_else(|| first_at(&self.matches, o.line))
        } else {
            // a new query: the newest match (the chat is read from its end)
            n.saturating_sub(1)
        };
        self.current() != old || !same_query
    }

    fn go(&mut self, forward: bool) {
        self.current = step(self.current, self.matches.len(), forward);
        self.scroll = 2;
    }

    /// The row scrolled into view this frame.
    fn scrolled(&mut self, ctx: &egui::Context) {
        self.scroll = self.scroll.saturating_sub(1);
        if self.scroll > 0 {
            ctx.request_repaint();
        }
    }
}

/// The find field (focus, Esc).
pub(super) fn input_id(task: u64) -> egui::Id {
    egui::Id::unique(("agent_wb_find", task))
}

/// ⌘F opens the bar (Ctrl+F elsewhere — only when no terminal or other field has the keyboard
/// there); Esc closes it before it would stop a running agent. True when Esc was taken.
pub(super) fn keys(ctx: &egui::Context, t: &mut Task) -> bool {
    use egui::{Key, Modifiers as M};
    let focused = ctx.memory(|m| m.focused());
    let mine = focused.is_none()
        || focused == Some(input_id(t.id))
        || focused == Some(super::input_id(t.id));
    let allowed = cfg!(target_os = "macos") || mine;
    if allowed && ctx.input_mut(|i| !i.modifiers.shift && i.consume_key(M::COMMAND, Key::F)) {
        t.x.wb.find.show(None, None);
        if t.pane == Pane::Terminal {
            t.pane = Pane::Chat;
        }
    }
    if !t.x.wb.find.open || !ctx.input(|i| i.key_pressed(Key::Escape)) {
        return false;
    }
    if !mine
        || super::composer::menu_open(ctx, t)
        || t.renaming.is_some()
        || egui::Popup::is_any_open(ctx)
    {
        return false;
    }
    ctx.input_mut(|i| i.consume_key(M::NONE, Key::Escape));
    if focused == Some(input_id(t.id)) {
        ctx.memory_mut(|m| m.surrender_focus(input_id(t.id)));
    }
    t.x.wb.find.close();
    true
}

/// Unfold what hides `m`: its activity row, or your long message (`ChatState::expanded`).
fn reveal(t: &mut Task, m: Match) {
    let Some(l) = t.log.get(m.line) else { return };
    if l.role == Role::You {
        t.x.wb.expanded.insert(m.line);
        return;
    }
    for row in model::rows(&t.log) {
        if let Row::Activity(a) = row {
            if a.lines.contains(&m.line) {
                t.x.wb.expanded.insert(a.first);
                return;
            }
        }
    }
}

/// A small painted icon button.
fn icon_button(ui: &mut egui::Ui, icon: &str, enabled: bool, lk: &Look) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 22.0), sense);
    if ui.is_rect_visible(rect) {
        let hot = enabled && resp.hovered();
        if hot {
            ui.painter().rect_filled(rect, 6.0, lk.raised);
        }
        let c = match (enabled, hot) {
            (false, _) => lk.p.faint.gamma_multiply(0.6),
            (true, true) => lk.p.text,
            (true, false) => lk.p.subtext,
        };
        crate::icons::paint(ui.painter(), icon, rect.center(), 14.0, c);
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The bar, over the conversation (nothing while it's closed).
pub(super) fn bar(ui: &mut egui::Ui, t: &mut Task, lk: &Look) {
    if !t.x.wb.find.open {
        return;
    }
    let p = lk.p;
    let ctx = ui.ctx().clone();
    let id = input_id(t.id);
    // Enter / ⇧Enter while the field has the keyboard (before the field would lose it)
    let (prev, next) = if ctx.memory(|m| m.has_focus(id)) {
        ctx.input_mut(|i| {
            let prev = i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter);
            (prev, i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        })
    } else {
        (false, false)
    };
    let mut close = false;
    let mut again = false;
    super::column(ui, |ui| {
        egui::Frame::new()
            .fill(lk.panel)
            .stroke(Stroke::new(1.0, lk.card_line))
            .corner_radius(9.0)
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let f = &mut t.x.wb.find;
                if prev || next {
                    f.go(next);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
                    crate::icons::paint(ui.painter(), "search", r.center(), 14.0, p.faint);
                    let n = f.matches.len();
                    let count = if f.query.trim().is_empty() {
                        String::new()
                    } else {
                        count_text(f.current, n)
                    };
                    let cg = ui.painter().layout_no_wrap(
                        count.clone(),
                        FontId::proportional(12.0),
                        Color32::PLACEHOLDER,
                    );
                    let right = cg.size().x + 3.0 * 28.0 + 16.0;
                    let w = (ui.available_width() - right).max(80.0);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut f.query)
                            .id(id)
                            .hint_text("Find in this chat")
                            .frame(egui::Frame::NONE)
                            .font(FontId::proportional(13.5))
                            .desired_width(w),
                    );
                    if std::mem::take(&mut f.focus) {
                        r.request_focus();
                        let mut s = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
                        s.cursor
                            .set_char_range(Some(egui::text::CCursorRange::select_all_str(
                                &f.query,
                            )));
                        egui::TextEdit::store_state(&ctx, id, s);
                    }
                    let c = if n == 0 && !count.is_empty() {
                        p.red
                    } else {
                        p.faint
                    };
                    let (cr, _) = ui.allocate_exact_size(vec2(cg.size().x, 22.0), Sense::hover());
                    ui.painter()
                        .galley(pos2(cr.left(), cr.center().y - cg.size().y / 2.0), cg, c);
                    ui.add_space(6.0);
                    let key = |k: &str| theme::shortcut(k);
                    if icon_button(ui, "up", n > 0, lk)
                        .on_hover_text("Previous match (⇧Enter)")
                        .clicked()
                    {
                        f.go(false);
                    }
                    if icon_button(ui, "down", n > 0, lk)
                        .on_hover_text("Next match (Enter)")
                        .clicked()
                    {
                        f.go(true);
                    }
                    if icon_button(ui, "x", true, lk)
                        .on_hover_text(format!("Close (Esc) — {} finds again", key("F")))
                        .clicked()
                    {
                        close = true;
                    }
                });
                // the current match in its words
                if let Some(m) = f.current() {
                    if let Some(l) = t.log.get(m.line) {
                        let (text, range) = excerpt(&l.text, m.start, m.end, 70);
                        let who = match l.role {
                            Role::You => "You",
                            Role::Agent => t.kind.name(),
                            Role::Tool => "Tool",
                            Role::Info => "Info",
                            Role::Error => "Error",
                        };
                        let job = excerpt_job(&format!("{who} · "), &text, range, 12.0, lk);
                        let r = ui
                            .add(egui::Label::new(job).truncate().sense(Sense::click()))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Show it again");
                        if r.clicked() {
                            again = true;
                        }
                    }
                }
            });
    });
    ui.add_space(6.0);
    if close {
        t.x.wb.find.close();
        return;
    }
    if again {
        t.x.wb.find.scroll = 2;
    }
    let f = &mut t.x.wb.find;
    let moved = f.refresh(&t.log) || prev || next;
    if moved {
        f.scroll = 2;
        if let Some(m) = f.current() {
            reveal(t, m);
        }
        ctx.request_repaint();
    } else if prev || next {
        ctx.request_repaint();
    }
}

/// `lead` + `text` on one line, `range` of `text` marked (the find bar, the jump bar's hits).
pub(in crate::agents) fn excerpt_job(
    lead: &str,
    text: &str,
    range: Range<usize>,
    size: f32,
    lk: &Look,
) -> egui::text::LayoutJob {
    let p = lk.p;
    let font = FontId::proportional(size);
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat::simple(font.clone(), p.subtext);
    job.append(lead, 0.0, egui::TextFormat::simple(font.clone(), p.faint));
    let (s, e) = (range.start.min(text.len()), range.end.min(text.len()));
    let ok = text.is_char_boundary(s) && text.is_char_boundary(e);
    if !ok {
        job.append(text, 0.0, plain);
        return job;
    }
    job.append(&text[..s], 0.0, plain.clone());
    job.append(
        &text[s..e],
        0.0,
        egui::TextFormat {
            font_id: font,
            color: p.text_strong,
            background: mark_fill(p, true),
            ..Default::default()
        },
    );
    job.append(&text[e..], 0.0, plain);
    job.wrap.max_rows = 1;
    job
}

/// The tint of a matching row (stronger for the current one).
pub(in crate::agents) fn mark_fill(p: &theme::Palette, current: bool) -> Color32 {
    let a = match (p.dark, current) {
        (true, true) => 0.30,
        (true, false) => 0.12,
        (false, true) => 0.32,
        (false, false) => 0.14,
    };
    theme::alpha(p.yellow, a)
}

/// What the conversation marks this frame: the lines with a match, the current one's line,
/// whether its row should be scrolled to.
pub(super) struct Marks {
    lines: HashSet<usize>,
    current: Option<usize>,
    scroll: bool,
}

impl Marks {
    /// None while the bar is closed or nothing matches.
    pub(super) fn of(t: &Task) -> Option<Marks> {
        let f = &t.x.wb.find;
        if !f.open || f.matches.is_empty() {
            return None;
        }
        Some(Marks {
            lines: f.matches.iter().map(|m| m.line).collect(),
            current: f.current().map(|m| m.line),
            scroll: f.scroll > 0,
        })
    }

    /// Whether `row` has a match: None, Some(false), or Some(true) = the current one.
    fn state(&self, row: &Row) -> Option<bool> {
        let lines: &[usize] = match row {
            Row::Line(i) => std::slice::from_ref(i),
            Row::Activity(a) => &a.lines,
        };
        if self.current.is_some_and(|c| lines.contains(&c)) {
            return Some(true);
        }
        lines
            .iter()
            .any(|i| self.lines.contains(i))
            .then_some(false)
    }

    /// Before a row is drawn: a place for its tint, under it.
    pub(super) fn under(ui: &egui::Ui) -> egui::layers::ShapeIdx {
        ui.painter().add(egui::Shape::Noop)
    }

    /// After a row was drawn (or skipped, `bg` None): tint it, and scroll to it when it holds
    /// the current match. True when it scrolled.
    pub(super) fn mark(
        &self,
        ui: &egui::Ui,
        row: &Row,
        rect: Rect,
        bg: Option<egui::layers::ShapeIdx>,
        lk: &Look,
    ) -> bool {
        let Some(current) = self.state(row) else {
            return false;
        };
        if let Some(bg) = bg {
            let r = rect.expand2(vec2(8.0, 4.0));
            let stroke = if current {
                Stroke::new(1.5, theme::alpha(lk.p.yellow, 0.8))
            } else {
                Stroke::NONE
            };
            ui.painter().set(
                bg,
                egui::Shape::Rect(egui::epaint::RectShape::new(
                    r,
                    8.0,
                    mark_fill(lk.p, current),
                    stroke,
                    egui::StrokeKind::Outside,
                )),
            );
        }
        if current && self.scroll {
            let tall = rect.height() > ui.clip_rect().height() * 0.6;
            let align = if tall {
                egui::Align::Min
            } else {
                egui::Align::Center
            };
            ui.scroll_to_rect(rect, Some(align));
            return true;
        }
        false
    }
}

/// The current row was scrolled to this frame.
pub(super) fn scrolled(t: &mut Task, ctx: &egui::Context) {
    t.x.wb.find.scrolled(ctx);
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

    #[test]
    fn finds_case_insensitively_with_byte_ranges() {
        assert_eq!(
            find_text("Orders and ORDERS, orders", "orders", 10),
            vec![(0, 6), (11, 17), (19, 25)]
        );
        assert_eq!(find_text("Orders", "", 10), vec![]);
        assert_eq!(
            find_text("aaaa", "aa", 10),
            vec![(0, 2), (2, 4)],
            "no overlaps"
        );
        assert_eq!(find_text("orders orders", "orders", 1).len(), 1, "capped");
        // Thai (no case) and accented letters keep their byte positions
        let th = "แก้ หน้าคำสั่งซื้อ ให้เร็วขึ้น";
        let hits = find_text(th, "คำสั่งซื้อ", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(&th[hits[0].0..hits[0].1], "คำสั่งซื้อ");
        let s = "Ünïcode ÜNÏCODE";
        let hits = find_text(s, "ünïcode", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(&s[hits[1].0..hits[1].1], "ÜNÏCODE");
        // a letter whose lower case is longer (İ → i̇) still maps back to whole characters
        let s = "İstanbul orders";
        let hits = find_text(s, "orders", 10);
        assert_eq!(&s[hits[0].0..hits[0].1], "orders");
    }

    #[test]
    fn finds_over_every_kind_of_line() {
        let l = log(&[
            (Role::You, "Write tests for the orders API"),
            (Role::Tool, "Read src/orders.rs"),
            (Role::Info, "Turn done · 1 file"),
            (Role::Agent, "I added a test module to src/Orders.rs"),
            (Role::Error, "orders failed"),
        ]);
        let m = find_log(&l, "ORDERS", 100);
        assert_eq!(
            m.iter().map(|m| m.line).collect::<Vec<_>>(),
            vec![0, 1, 3, 4]
        );
        assert_eq!(&l[3].text[m[2].start..m[2].end], "Orders");
        assert_eq!(find_log(&l, "orders", 2).len(), 2, "capped");
        assert!(find_log(&l, "nothing like it", 100).is_empty());
    }

    #[test]
    fn next_and_previous_go_round() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(1, 3, false), 0);
        assert_eq!(step(0, 0, true), 0);
        assert_eq!(step(5, 0, false), 0);
        let ms = [
            Match {
                line: 1,
                start: 0,
                end: 1,
            },
            Match {
                line: 4,
                start: 0,
                end: 1,
            },
            Match {
                line: 4,
                start: 3,
                end: 4,
            },
        ];
        assert_eq!(first_at(&ms, 0), 0);
        assert_eq!(first_at(&ms, 2), 1);
        assert_eq!(first_at(&ms, 4), 1);
        assert_eq!(first_at(&ms, 9), 2, "none after it: the last one");
        assert_eq!(first_at(&[], 3), 0);
        assert_eq!(count_text(2, 12), "3 of 12");
        assert_eq!(
            count_text(0, MAX_MATCHES + 1),
            format!("1 of {MAX_MATCHES}+")
        );
        assert_eq!(count_text(0, 0), "No matches");
    }

    #[test]
    fn excerpts_are_one_line_around_the_match() {
        let text = "Line one\n\nThe   orders handler returns every order at once; add paging.";
        let (s, e) = find_text(text, "orders", 1)[0];
        let (x, r) = excerpt(text, s, e, 12);
        assert!(!x.contains('\n'), "{x}");
        assert_eq!(&x[r.clone()], "orders");
        assert!(x.starts_with('…') && x.ends_with('…'), "{x}");
        assert!(
            x.contains("The orders handler"),
            "spaces kept, runs squashed: {x}"
        );
        // short text: nothing cut
        let (x, r) = excerpt("fix orders", 4, 10, 40);
        assert_eq!(x, "fix orders");
        assert_eq!(r, 4..10);
        // Thai around the match
        let th = "ผมแก้หน้ารายการคำสั่งซื้อแล้ว และเพิ่มการแบ่งหน้า";
        let (s, e) = find_text(th, "คำสั่งซื้อ", 1)[0];
        let (x, r) = excerpt(th, s, e, 5);
        assert_eq!(&x[r], "คำสั่งซื้อ");
        assert!(x.starts_with('…') && x.ends_with('…'), "{x}");
    }

    #[test]
    fn the_bar_follows_its_query_and_the_log() {
        let mut l = log(&[
            (Role::You, "orders one"),
            (Role::Agent, "no"),
            (Role::Agent, "orders two"),
        ]);
        let mut f = FindState::default();
        f.show(Some("orders"), None);
        assert!(f.refresh(&l));
        assert_eq!(
            f.current().unwrap().line,
            2,
            "a new query starts at the newest"
        );
        f.go(true);
        assert_eq!(f.current().unwrap().line, 0, "round to the first");
        // a new line with a match: the current one stays
        l.push(Line::new(Role::Agent, "orders three".into()));
        assert!(!f.refresh(&l));
        assert_eq!(f.current().unwrap().line, 0);
        assert_eq!(f.matches.len(), 3);
        // opened at a line (a hit of the global search)
        f.show(Some("orders"), Some(1));
        f.refresh(&l);
        assert_eq!(f.current().unwrap().line, 2);
        f.close();
        assert!(f.current().is_none() && !f.open);
    }

    /// A chat whose turn "runs" (a runner nobody feeds: no agent process), with a long log.
    fn running_chat(ctx: &egui::Context) -> crate::agents::Agents {
        use crate::agents::{AgentKind, Agents, Extra, Msg, Runner, StartMode, Status};
        use std::collections::{HashMap, VecDeque};
        let mut a = Agents::new(
            ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let (tx, rx) = std::sync::mpsc::channel::<Msg>();
        std::mem::forget(tx);
        let mut lines = vec![Line::new(
            Role::You,
            "Write tests for the orders API".into(),
        )];
        for k in 0..150 {
            lines.push(Line::new(
                Role::Agent,
                format!("Note {k} about nothing in particular"),
            ));
        }
        lines.push(Line::new(Role::Tool, "Read src/orders.rs".into()));
        lines.push(Line::new(Role::Tool, "Edit src/lib.rs".into()));
        lines.push(Line::new(
            Role::Agent,
            "Added tests for the ORDERS list".into(),
        ));
        a.tasks.push(Task {
            id: 1,
            kind: AgentKind::Claude,
            title: "Orders tests".into(),
            repo: std::path::PathBuf::new(),
            worktree: std::path::PathBuf::from("/nonexistent/foxgit-find-test"),
            branch: "agent/x".into(),
            base: "main".into(),
            run_commands: true,
            status: Status::Running,
            session: None,
            log: lines,
            cost: 0.0,
            changes: (0, 0),
            worktree_ready: false,
            queue: VecDeque::new(),
            input: String::new(),
            started: Some(std::time::Instant::now()),
            runner: Some(Runner {
                io: None,
                rx,
                child: std::sync::Arc::new(std::sync::Mutex::new(None)),
                got_result: false,
                idle_since: None,
            }),
            pane: Pane::Chat,
            run: crate::runner::RunPanel::embedded(Vec::new()),
            model: String::new(),
            plan: false,
            profile: None,
            envs: Vec::new(),
            group: None,
            review: Default::default(),
            renaming: None,
            mode: StartMode::Chat,
            launch: None,
            creating: None,
            x: Extra::default(),
        });
        a
    }

    fn frame(ctx: &egui::Context, a: &mut crate::agents::Agents, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 760.0))),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            let _ = a.task_view(ui, 1);
        });
        out.drop_without_applying_deltas();
    }

    fn key(k: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Real frames: ⌘F opens the bar with the keyboard in it, typing finds, Enter / ⇧Enter
    /// move (unfolding the activity row of a tool line), Esc closes the bar without stopping
    /// the running agent — the next Esc stops it.
    #[test]
    fn command_f_enter_and_esc_drive_a_real_frame() {
        use egui::{Key, Modifiers as M};
        let ctx = egui::Context::default();
        let mut a = running_chat(&ctx);
        let find = |a: &crate::agents::Agents| {
            let f = &a.tasks[0].x.wb.find;
            (f.open, f.current().map(|m| m.line), f.matches.len())
        };
        frame(&ctx, &mut a, vec![]);
        frame(&ctx, &mut a, vec![key(Key::F, M::COMMAND)]);
        frame(&ctx, &mut a, vec![]);
        assert!(find(&a).0, "⌘F opens the bar");
        assert!(
            ctx.memory(|m| m.has_focus(input_id(1))),
            "its field has the keyboard"
        );
        frame(&ctx, &mut a, vec![egui::Event::Text("orders".into())]);
        frame(&ctx, &mut a, vec![]);
        assert_eq!(a.tasks[0].x.wb.find.query, "orders");
        let (_, cur, n) = find(&a);
        assert_eq!(n, 3);
        assert_eq!(cur, Some(153), "the newest first");
        // ⇧Enter: the one before — a tool line, so its activity row unfolds
        frame(&ctx, &mut a, vec![key(Key::Enter, M::SHIFT)]);
        assert_eq!(find(&a).1, Some(151));
        assert!(
            a.tasks[0].x.wb.expanded.contains(&151),
            "its activity row opens"
        );
        assert!(
            ctx.memory(|m| m.has_focus(input_id(1))),
            "Enter keeps the field"
        );
        // Enter: the next one, round to the first
        frame(&ctx, &mut a, vec![key(Key::Enter, M::NONE)]);
        frame(&ctx, &mut a, vec![key(Key::Enter, M::NONE)]);
        assert_eq!(find(&a).1, Some(0));
        assert!(
            a.tasks[0].x.wb.expanded.contains(&0),
            "your message unfolds"
        );
        for _ in 0..3 {
            frame(&ctx, &mut a, vec![]);
        }
        assert_eq!(a.tasks[0].x.wb.find.scroll, 0, "scrolled to it");
        // Esc closes the bar; the agent keeps working
        frame(&ctx, &mut a, vec![key(Key::Escape, M::NONE)]);
        assert!(!find(&a).0, "Esc closes the bar");
        assert_eq!(
            a.tasks[0].status,
            crate::agents::Status::Running,
            "and doesn't stop the agent"
        );
        // the next Esc (nothing focused) stops it
        ctx.memory_mut(|m| m.surrender_focus(input_id(1)));
        frame(&ctx, &mut a, vec![key(Key::Escape, M::NONE)]);
        assert_eq!(
            a.tasks[0].status,
            crate::agents::Status::Stopped,
            "then Esc stops it"
        );
        // ⌘F from the global search: on a query, at a line
        a.find_in_chat(1, "orders", Some(100));
        frame(&ctx, &mut a, vec![]);
        assert_eq!(find(&a).1, Some(151));
    }
}
