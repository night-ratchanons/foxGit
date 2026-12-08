//! Split panes in an agent chat (like Orca): the chat's tabs — Chat, Changes, Terminal, and any
//! later kind of [`Pane`] — side by side in two or three resizable panes, each with its own small
//! tab strip. ⌘\ toggles the split.
//!
//! `Agents::task_view` hands the drawing to [`task_view`]. Unsplit, the chat is drawn once, as
//! before. Split, `Agents::task_part` runs once per pane with that pane's tab in `Task::pane`:
//! the first run also draws the header (full width), and the pane with the Chat tab (else the
//! first one) gets the message box and the merge / push buttons. Inside `task_part`,
//! [`Part::enter`] gives each run its pane's own `Ui`, so every tab draws into its own rect —
//! the terminal sizes its PTY to the pane, the Changes comments work as in one pane.
//! The layout math is pure and unit-tested (below).

use super::{Agents, Pane, Task, TaskAction};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Rect, RichText};

/// Every kind of tab a pane can show, in strip order — also the order new panes are filled in, so
/// Files comes last (a 3-way split is Chat | Changes | Terminal). A new `Pane` variant goes here
/// too (and in [`label`]).
pub const KINDS: [Pane; 4] = [Pane::Chat, Pane::Changes, Pane::Terminal, Pane::Files];
/// At most this many panes side by side.
pub const MAX: usize = 3;
/// Space between two panes (the divider you drag).
const GAP: f32 = 7.0;
/// Narrowest a pane gets while dragging a divider (when the window is wide enough).
const MIN_W: f32 = 220.0;

/// ⌘\ (Ctrl+\ elsewhere): split / unsplit the open chat.
pub const SHORTCUT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Backslash);

/// Tab-strip label of a kind of tab.
pub fn label(kind: Pane) -> &'static str {
    match kind {
        Pane::Chat => "💬 Chat",
        Pane::Changes => "Changes",
        Pane::Files => "Files",
        Pane::Terminal => "⌨ Terminal",
    }
}

/// How one chat is split (saved with the chat).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Panes side by side; 1 = not split (the header's tabs pick what is shown).
    pub n: usize,
    /// What each pane shows, left to right. Kept when unsplit, so ⌘\ brings the same split back.
    pub kinds: Vec<Pane>,
    /// Width shares of two and of three panes (each sums to 1), kept apart so switching
    /// between them keeps both.
    pub r2: Vec<f32>,
    pub r3: Vec<f32>,
    /// Panes before the last unsplit (⌘\ splits the same way again).
    pub last: usize,
    /// The pane clicked last: ⌘\ unsplits to its tab, and a tab asked for elsewhere replaces it.
    #[serde(skip)]
    pub active: usize,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            n: 1,
            kinds: Vec::new(),
            r2: Vec::new(),
            r3: Vec::new(),
            last: 2,
            active: 0,
        }
    }
}

impl Layout {
    pub fn is_split(&self) -> bool {
        self.n > 1 && self.kinds.len() >= self.n
    }

    /// The panes shown now (empty when unsplit).
    pub fn shown(&self) -> &[Pane] {
        if self.is_split() {
            &self.kinds[..self.n]
        } else {
            &[]
        }
    }

    /// Width shares of the panes shown now.
    pub fn ratios(&self) -> Vec<f32> {
        match self.n {
            2 => normalized(&self.r2, 2),
            3 => normalized(&self.r3, 3),
            n => vec![1.0 / n.max(1) as f32; n.max(1)],
        }
    }

    fn set_ratios(&mut self, r: Vec<f32>) {
        match r.len() {
            2 => self.r2 = r,
            3 => self.r3 = r,
            _ => {}
        }
    }

    /// Split into `n` panes (1 = back to a single tab). `current` is the tab shown now; it
    /// goes into the first pane. Returns the tab the chat shows afterwards when unsplit.
    pub fn split(&mut self, n: usize, current: Pane) -> Pane {
        let n = n.clamp(1, MAX);
        if n == 1 {
            if !self.is_split() {
                return current;
            }
            let keep = self.shown().get(self.active).copied().unwrap_or(current);
            self.last = self.n;
            self.n = 1;
            return keep;
        }
        let first = if self.is_split() {
            self.kinds[0]
        } else {
            current
        };
        self.kinds = kinds_for(n, first, &self.kinds);
        self.n = self.kinds.len();
        if self.n < 2 {
            self.n = 1;
        }
        self.active = self.active.min(self.n - 1);
        current
    }

    /// ⌘\: unsplit to the active pane's tab, or split again the way it was last time (two
    /// panes the first time). Returns the tab the chat shows when unsplit.
    pub fn toggle(&mut self, current: Pane) -> Pane {
        if self.is_split() {
            self.split(1, current)
        } else {
            self.active = 0;
            self.split(self.last.max(2), current)
        }
    }

    /// Put `kind` into pane `slot`; if it is elsewhere in `kinds` (shown or not) the two swap,
    /// so a tab is never shown twice.
    fn put(&mut self, slot: usize, kind: Pane) {
        match self.kinds.iter().position(|k| *k == kind) {
            Some(j) => self.kinds.swap(j, slot),
            None => self.kinds[slot] = kind,
        }
    }

    /// Show `kind` in pane `slot` (a pane showing it already swaps with this one).
    pub fn pick(&mut self, slot: usize, kind: Pane) {
        if !self.is_split() || slot >= self.n {
            return;
        }
        self.put(slot, kind);
        self.active = slot;
    }

    /// Close pane `slot`. Returns the tab left when that ends the split.
    pub fn close(&mut self, slot: usize) -> Option<Pane> {
        if !self.is_split() || slot >= self.n {
            return None;
        }
        let k = self.kinds.remove(slot);
        // keep it at the end, so splitting again later brings it back
        self.kinds.push(k);
        self.n -= 1;
        self.active = self.active.min(self.n - 1);
        if self.n < 2 {
            self.n = 1;
            self.last = 2;
            return self.kinds.first().copied();
        }
        None
    }

    /// Something asked for tab `want` (e.g. "Send to the agent" → Chat): make it visible. If
    /// no pane has it, it replaces the active pane, unless that one holds the Chat (whose message
    /// box you may be typing in) — then the last other pane.
    pub fn focus(&mut self, want: Pane) {
        if !self.is_split() {
            return;
        }
        if let Some(j) = self.shown().iter().position(|k| *k == want) {
            self.active = j;
            return;
        }
        let target = if self.kinds[self.active.min(self.n - 1)] != Pane::Chat {
            self.active.min(self.n - 1)
        } else {
            (0..self.n)
                .rev()
                .find(|&j| self.kinds[j] != Pane::Chat)
                .unwrap_or(self.n - 1)
        };
        self.put(target, want);
        self.active = target;
    }

    /// The pane that carries the message box and the merge / push buttons: the Chat pane, else
    /// the first.
    pub fn input_slot(&self) -> usize {
        self.shown()
            .iter()
            .position(|k| *k == Pane::Chat)
            .unwrap_or(0)
    }
}

/// `n` different tabs for a split: `first`, then the ones shown before (in their order), then
/// the rest of [`KINDS`].
pub fn kinds_for(n: usize, first: Pane, prev: &[Pane]) -> Vec<Pane> {
    let mut v = vec![first];
    for k in prev.iter().chain(KINDS.iter()) {
        if v.len() >= n {
            break;
        }
        if !v.contains(k) {
            v.push(*k);
        }
    }
    v
}

/// Starting widths: two equal panes; with three, the first (usually the chat) a bit wider.
pub fn default_ratios(n: usize) -> Vec<f32> {
    match n {
        3 => vec![0.4, 0.3, 0.3],
        n => vec![1.0 / n.max(1) as f32; n.max(1)],
    }
}

/// `r` as `n` positive shares that sum to 1 (the defaults when it doesn't fit).
pub fn normalized(r: &[f32], n: usize) -> Vec<f32> {
    if r.len() != n || r.iter().any(|x| !x.is_finite() || *x <= 0.0) {
        return default_ratios(n);
    }
    let sum: f32 = r.iter().sum();
    r.iter().map(|x| x / sum).collect()
}

/// Rects of panes side by side in `area`, `gap` apart, sized by `ratios`.
pub fn rects(area: Rect, ratios: &[f32], gap: f32) -> Vec<Rect> {
    let n = ratios.len().max(1);
    let content = (area.width() - gap * (n - 1) as f32).max(0.0);
    let mut out = Vec::with_capacity(n);
    let mut x = area.left();
    for (i, r) in ratios.iter().enumerate() {
        let w = if i + 1 == n {
            (area.right() - x).max(0.0)
        } else {
            (content * r).round()
        };
        out.push(Rect::from_min_max(
            pos2(x, area.top()),
            pos2(x + w, area.bottom()),
        ));
        x += w + gap;
    }
    out
}

/// Ratios after dragging the divider between pane `i` and `i + 1` by `dx` points; `total` is
/// the width the panes share (without the gaps). Neither pane gets narrower than `min_w` (or
/// than an even share, when there isn't room for that).
pub fn drag(ratios: &[f32], i: usize, dx: f32, total: f32, min_w: f32) -> Vec<f32> {
    let mut r = ratios.to_vec();
    if i + 1 >= r.len() || total <= 0.0 {
        return r;
    }
    let min = (min_w / total).min(1.0 / r.len() as f32 * 0.9);
    let d = (dx / total).clamp(min - r[i], r[i + 1] - min);
    if d.is_finite() {
        r[i] += d;
        r[i + 1] -= d;
    }
    r
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Which part of a chat one `Agents::task_part` call draws (one per pane when split).
pub struct Part {
    slot: usize,
    split: bool,
    kinds: Vec<Pane>,
    input_slot: usize,
    ratios: Vec<f32>,
    /// Filled by the first pane's `enter` (below the header), used by the others.
    rects: Vec<Rect>,
    /// What this call ends up drawing (its pane's tab, after the strip).
    shown: Option<Pane>,
    /// Tabs asked for during this frame (by the header or a tab), shown afterwards.
    wants: Vec<Pane>,
    /// Tab strip clicks: (slot, kind) to show / slot to close.
    picks: Vec<(usize, Pane)>,
    closes: Vec<usize>,
    /// `Task::pane` as the header left it (the tab to show if the header ended the split).
    header_pane: Option<Pane>,
}

impl Part {
    /// The whole chat in one piece (not split).
    pub fn single() -> Self {
        Self {
            slot: 0,
            split: false,
            kinds: Vec::new(),
            input_slot: 0,
            ratios: vec![1.0],
            rects: Vec::new(),
            shown: None,
            wants: Vec::new(),
            picks: Vec::new(),
            closes: Vec::new(),
            header_pane: None,
        }
    }

    /// This call draws the header (the only call, or the first pane's).
    pub fn first(&self) -> bool {
        self.slot == 0
    }

    pub fn split(&self) -> bool {
        self.split
    }

    /// This call's pane carries the message box and the merge / push buttons.
    pub fn input(&self) -> bool {
        !self.split || self.slot == self.input_slot
    }

    /// The "n file(s) changed" text left of the merge / push buttons — not in a (narrow) pane,
    /// where the buttons need the room and the Changes tab shows the count.
    pub fn status(&self, ui: &mut egui::Ui, text: RichText) {
        if !self.split {
            ui.label(text);
        }
    }

    /// The merge / push buttons: one right-aligned row. In a pane they are a bit smaller, and
    /// what doesn't fit is cut off at the pane's edge — an overflowing row would otherwise widen
    /// the whole pane (and everything under it) past its divider.
    pub fn actions<R>(&self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let l = egui::Layout::right_to_left(egui::Align::Center);
        if !self.split {
            return ui.with_layout(l, add).inner;
        }
        let rect = ui.available_rect_before_wrap();
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(l));
        row.shrink_clip_rect(rect);
        row.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        row.spacing_mut().button_padding = vec2(6.0, 2.0);
        row.spacing_mut().item_spacing.x = 4.0;
        let r = add(&mut row);
        let used = row.min_rect().intersect(rect);
        ui.advance_cursor_after_rect(Rect::from_min_max(
            pos2(rect.left(), used.top()),
            pos2(rect.right(), used.bottom().max(used.top())),
        ));
        r
    }

    /// The rest of the chat (everything below the header) goes into the returned `Ui`: the
    /// area left, or this pane's part of it (with its tab strip on top).
    pub fn enter(&mut self, ui: &mut egui::Ui, t: &mut Task) -> egui::Ui {
        if self.slot == 0 {
            let area = ui.available_rect_before_wrap();
            self.rects = if self.split {
                rects(area, &self.ratios, GAP)
            } else {
                vec![area]
            };
        }
        let rect = self
            .rects
            .get(self.slot)
            .copied()
            .unwrap_or_else(|| ui.available_rect_before_wrap());
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("agent_pane_body", self.slot))
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.shrink_clip_rect(rect);
        if !self.split {
            return child;
        }
        // the header (or something in it) asked for another tab: show it after this frame
        let mine = self.kinds[self.slot];
        if self.slot == 0 {
            self.header_pane = Some(t.pane);
        }
        if t.pane != mine {
            self.wants.push(t.pane);
        }
        t.pane = mine;
        self.tab_strip(&mut child, t);
        self.shown = Some(t.pane);
        child
    }

    /// The small tab strip on top of a pane: its tab, and × to close the pane.
    fn tab_strip(&mut self, ui: &mut egui::Ui, t: &mut Task) {
        let p = pal(ui);
        let slot = self.slot;
        egui::Panel::top(("agent_pane_tabs", slot))
            .frame(theme::panel(p.mantle, 8, 4))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for k in KINDS {
                        let mut text = label(k).to_string();
                        if k == Pane::Changes {
                            let (files, commits) = t.changes;
                            if files + commits > 0 {
                                text = format!("Changes ({files})");
                            }
                        }
                        let on = t.pane == k;
                        let elsewhere = !on && self.kinds.contains(&k);
                        let rich = if on {
                            RichText::new(text).small().strong().color(p.text_strong)
                        } else if elsewhere {
                            RichText::new(text).small().color(p.faint)
                        } else {
                            RichText::new(text).small().color(p.subtext)
                        };
                        let r = ui
                            .add(egui::Button::selectable(on, rich).min_size(vec2(0.0, 22.0)))
                            .on_hover_text(if elsewhere {
                                "Shown in another pane — click to swap them"
                            } else {
                                "Show this tab in this pane"
                            });
                        if r.clicked() && !on {
                            self.picks.push((slot, k));
                            if k == Pane::Changes {
                                t.review.invalidate();
                            }
                            t.pane = k;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new(RichText::new("×").color(p.faint)).frame(false))
                            .on_hover_text("Close this pane")
                            .clicked()
                        {
                            self.closes.push(slot);
                        }
                        if slot == 0 {
                            ui.label(
                                RichText::new(format!("{} unsplit", theme::shortcut("\\")))
                                    .small()
                                    .color(p.faint),
                            );
                        }
                    });
                });
            });
    }
}

/// The Split control in the chat header: split into two / three panes, or back to one.
pub fn split_menu(ui: &mut egui::Ui, layout: &mut Layout, pane: &mut Pane) {
    let p = pal(ui);
    let text = if layout.is_split() {
        format!("▥ {} panes", layout.n)
    } else {
        "▥ Split".to_string()
    };
    let r = ui
        .add(egui::Button::new(RichText::new(text).color(p.subtext)).min_size(vec2(0.0, 26.0)))
        .on_hover_text(format!(
            "Show the chat's tabs side by side ({} toggles)",
            theme::shortcut("\\")
        ));
    egui::Popup::menu(&r).show(|ui| {
        ui.set_min_width(200.0);
        let n = if layout.is_split() { layout.n } else { 1 };
        for (k, name) in [(1, "One pane"), (2, "Two panes"), (3, "Three panes")] {
            let mut t = name.to_string();
            if k == 2 && n == 1 {
                t = format!("{name}   {}", theme::shortcut("\\"));
            }
            if ui.add(egui::Button::selectable(n == k, t)).clicked() {
                *pane = layout.split(k, *pane);
                ui.close();
            }
        }
        if layout.is_split() {
            ui.separator();
            if ui.button("Even widths").clicked() {
                layout.set_ratios(default_ratios(layout.n));
                ui.close();
            }
        }
    });
}

/// `Agents::task_view`: the chat in one piece, or split into panes.
pub(super) fn task_view(a: &mut Agents, ui: &mut egui::Ui, id: u64) -> Vec<TaskAction> {
    let toggle = ui.input_mut(|i| i.consume_shortcut(&SHORTCUT));
    let Some(t) = a.tasks.iter_mut().find(|t| t.id == id) else {
        return a.task_part(ui, id, &mut Part::single());
    };
    if toggle {
        t.pane = t.x.panes.toggle(t.pane);
    }
    if !t.x.panes.is_split() {
        return a.task_part(ui, id, &mut Part::single());
    }
    let layout = t.x.panes.clone();
    let kinds = layout.shown().to_vec();
    let mut part = Part {
        slot: 0,
        split: true,
        kinds: kinds.clone(),
        input_slot: layout.input_slot(),
        ratios: layout.ratios(),
        ..Part::single()
    };
    let full = ui.available_rect_before_wrap();
    let clicked_at = ui.input(|i| {
        i.pointer
            .primary_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    let mut out = Vec::new();
    for slot in 0..kinds.len() {
        part.slot = slot;
        part.shown = None;
        if slot == 0 {
            out.extend(a.task_part(ui, id, &mut part));
        } else {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("agent_pane", slot))
                    .max_rect(full),
            );
            out.extend(a.task_part(&mut child, id, &mut part));
        }
        // a tab asked for another one (e.g. a review sent to the agent → Chat)
        if let (Some(t), Some(shown)) = (a.tasks.iter().find(|t| t.id == id), part.shown) {
            if t.pane != shown {
                part.wants.push(t.pane);
            }
        }
    }
    let Some(t) = a.tasks.iter_mut().find(|t| t.id == id) else {
        return out;
    };
    let lay = &mut t.x.panes;
    if let Some(pos) = clicked_at {
        if let Some(j) = part.rects.iter().position(|r| r.contains(pos)) {
            lay.active = j;
        }
    }
    let changed = !part.picks.is_empty() || !part.closes.is_empty() || !part.wants.is_empty();
    for (slot, k) in part.picks.drain(..) {
        lay.pick(slot, k);
    }
    for want in part.wants.drain(..) {
        lay.focus(want);
    }
    let mut single = None;
    if let Some(&slot) = part.closes.first() {
        single = lay.close(slot);
    }
    // between frames `Task::pane` = the active pane's tab (what an unsplit chat shows)
    t.pane = match (single, lay.shown().get(lay.active)) {
        (Some(k), _) => k,
        (None, Some(k)) => *k,
        // the header's Split menu ended the split
        (None, None) => part.header_pane.unwrap_or(t.pane),
    };
    if changed {
        ui.ctx().request_repaint();
    }
    // dividers between the panes: drag to resize, double-click for even widths
    let p = pal(ui);
    let rects = part.rects.clone();
    let total: f32 = rects.iter().map(|r| r.width()).sum();
    for i in 0..rects.len().saturating_sub(1) {
        let r = Rect::from_min_max(
            pos2(rects[i].right(), rects[i].top()),
            pos2(rects[i + 1].left(), rects[i].bottom()),
        );
        let resp = ui.interact(
            r.expand2(vec2(2.0, 0.0)),
            ui.scope_id().with(("agent_pane_divider", id, i)),
            egui::Sense::click_and_drag(),
        );
        let hot = resp.hovered() || resp.dragged();
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if resp.dragged() {
            let next = drag(&lay.ratios(), i, resp.drag_delta().x, total, MIN_W);
            lay.set_ratios(next);
        }
        if resp.double_clicked() {
            lay.set_ratios(default_ratios(lay.n));
        }
        let x = r.center().x;
        ui.painter().line_segment(
            [pos2(x, r.top()), pos2(x, r.bottom())],
            egui::Stroke::new(
                if hot { 2.0 } else { 1.0 },
                if hot { p.accent } else { p.border },
            ),
        );
    }
    ui.advance_cursor_after_rect(full);
    out
}

/// Dev only (`FOXGIT_DEMO=agentsfake:split|split3`): a chat split into panes.
#[cfg(debug_assertions)]
pub(super) fn demo(t: &mut Task, which: &str) {
    t.x.panes = Layout::default();
    let n = if which == "split3" { 3 } else { 2 };
    t.pane = t.x.panes.split(n, Pane::Chat);
    t.input = "Also cover pagination @src/orders.rs".into();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(w: f32) -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), vec2(w, 400.0))
    }

    #[test]
    fn splits_keep_the_current_tab_first_and_never_repeat_one() {
        let mut l = Layout::default();
        assert!(!l.is_split());
        assert_eq!(l.split(2, Pane::Terminal), Pane::Terminal);
        assert_eq!(l.shown(), [Pane::Terminal, Pane::Chat]);
        l.split(3, Pane::Terminal);
        assert_eq!(l.shown(), [Pane::Terminal, Pane::Chat, Pane::Changes]);
        // picking a tab another pane shows swaps the two
        l.pick(2, Pane::Terminal);
        assert_eq!(l.shown(), [Pane::Changes, Pane::Chat, Pane::Terminal]);
        assert_eq!(l.active, 2);
        // unsplit → the active pane's tab
        assert_eq!(l.split(1, Pane::Chat), Pane::Terminal);
        assert!(!l.is_split());
        assert!(l.shown().is_empty());
        assert_eq!(l.input_slot(), 0);
    }

    #[test]
    fn toggle_brings_the_last_split_back() {
        let mut l = Layout::default();
        // first time: two panes, the current tab first
        assert_eq!(l.toggle(Pane::Changes), Pane::Changes);
        assert_eq!(l.shown(), [Pane::Changes, Pane::Chat]);
        l.split(3, Pane::Changes);
        l.active = 1;
        assert_eq!(
            l.toggle(Pane::Changes),
            Pane::Chat,
            "unsplits to the active pane"
        );
        assert!(!l.is_split());
        l.toggle(Pane::Chat);
        assert_eq!(l.n, 3, "three panes again");
        assert_eq!(l.shown()[0], Pane::Chat);
        assert_eq!(l.shown().len(), 3);
    }

    #[test]
    fn closing_panes_ends_the_split_with_the_one_left() {
        let mut l = Layout::default();
        l.split(3, Pane::Chat);
        assert_eq!(l.close(1), None);
        assert_eq!(l.shown(), [Pane::Chat, Pane::Terminal]);
        assert_eq!(l.close(0), Some(Pane::Terminal));
        assert!(!l.is_split());
        assert_eq!(l.close(0), None, "nothing to close when unsplit");
    }

    #[test]
    fn focus_shows_a_tab_without_covering_the_chat() {
        let mut l = Layout::default();
        l.split(2, Pane::Chat); // Chat | Changes
        l.active = 0;
        l.focus(Pane::Terminal);
        assert_eq!(l.shown(), [Pane::Chat, Pane::Terminal], "the chat stays");
        l.focus(Pane::Chat);
        assert_eq!(l.active, 0, "already visible: just becomes active");
        l.active = 1;
        l.focus(Pane::Changes);
        assert_eq!(l.shown(), [Pane::Chat, Pane::Changes]);
        // no Chat pane: asking for it replaces the active one
        let mut l = Layout::default();
        l.split(2, Pane::Changes); // Changes | Chat
        l.pick(1, Pane::Terminal); // Changes | Terminal
        assert_eq!(l.input_slot(), 0, "no chat: the first pane has the buttons");
        l.focus(Pane::Chat);
        assert_eq!(l.shown(), [Pane::Changes, Pane::Chat]);
        assert_eq!(l.input_slot(), 1);
    }

    #[test]
    fn rects_fill_the_area_with_gaps() {
        let r = rects(area(1000.0), &[0.5, 0.5], 10.0);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].left(), 100.0);
        assert_eq!(r[0].width(), 495.0);
        assert_eq!(r[1].left(), 605.0);
        assert_eq!(r[1].right(), 1100.0);
        let r = rects(area(907.0), &[0.4, 0.3, 0.3], 7.0);
        assert_eq!(
            r[2].right(),
            1007.0,
            "the last pane takes what rounding left"
        );
        assert!((r[1].left() - r[0].right() - 7.0).abs() < 0.01);
        for x in &r {
            assert_eq!(x.height(), 400.0);
        }
        let one = rects(area(300.0), &[1.0], 7.0);
        assert_eq!(one, vec![area(300.0)]);
    }

    #[test]
    fn dragging_a_divider_moves_width_between_its_neighbours_only() {
        let r = drag(&[0.4, 0.3, 0.3], 0, 100.0, 1000.0, 200.0);
        assert!((r[0] - 0.5).abs() < 1e-5 && (r[1] - 0.2).abs() < 1e-5);
        assert_eq!(r[2], 0.3);
        // never below the minimum width
        let r = drag(&[0.5, 0.5], 0, 900.0, 1000.0, 200.0);
        assert!((r[1] - 0.2).abs() < 1e-5, "{r:?}");
        let r = drag(&[0.5, 0.5], 0, -900.0, 1000.0, 200.0);
        assert!((r[0] - 0.2).abs() < 1e-5, "{r:?}");
        // a narrow window: the minimum shrinks to fit
        let r = drag(&[0.5, 0.5], 0, 900.0, 300.0, 200.0);
        assert!(r[1] > 0.0 && r[1] < 0.5);
        assert_eq!(drag(&[1.0], 0, 10.0, 100.0, 10.0), vec![1.0]);
    }

    #[test]
    fn ratios_are_kept_per_pane_count_and_cleaned() {
        assert_eq!(normalized(&[2.0, 2.0], 2), vec![0.5, 0.5]);
        assert_eq!(normalized(&[0.5], 2), default_ratios(2));
        assert_eq!(normalized(&[f32::NAN, 1.0], 2), default_ratios(2));
        assert_eq!(normalized(&[0.0, 1.0], 2), default_ratios(2));
        let mut l = Layout::default();
        l.split(2, Pane::Chat);
        l.set_ratios(vec![0.7, 0.3]);
        l.split(3, Pane::Chat);
        assert_eq!(l.ratios(), default_ratios(3));
        l.split(2, Pane::Chat);
        assert_eq!(l.ratios(), vec![0.7, 0.3]);
        // saved and read back (RON, like the app's storage)
        let text = serde_json::to_string(&l).unwrap();
        let back: Layout = serde_json::from_str(&text).unwrap();
        assert_eq!(back.shown(), l.shown());
        assert_eq!(back.ratios(), l.ratios());
        let old: Layout = serde_json::from_str("{}").unwrap();
        assert!(!old.is_split());
    }

    #[test]
    fn kinds_for_fills_from_the_previous_split_then_the_rest() {
        assert_eq!(
            kinds_for(3, Pane::Terminal, &[Pane::Changes]),
            [Pane::Terminal, Pane::Changes, Pane::Chat]
        );
        assert_eq!(
            kinds_for(2, Pane::Chat, &[Pane::Chat]),
            [Pane::Chat, Pane::Changes]
        );
        assert_eq!(kinds_for(1, Pane::Chat, &[]), [Pane::Chat]);
    }
}
