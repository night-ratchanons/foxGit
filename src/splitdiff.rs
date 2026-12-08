//! Side-by-side diff: old lines on the left, new lines on the right, aligned row by row (a run
//! of removed lines is paired with the added lines that follow it, like the word diff; the
//! shorter side is padded with empty cells). Hunk headers span both columns. One vertical
//! scroll (virtualized, uniform rows) and one shared horizontal offset for both columns.
//!
//! Staging works like in the unified view and uses the same selection (indices into
//! `FileDiff::lines`, so `FileDiff::build_patch` stays byte-exact): click / drag removed lines
//! on the left and added lines on the right; hunk buttons sit on the hunk header rows.

use crate::codeline::{self, Look};
use crate::diffview::{hunk_buttons, Partial, PartialOp};
use crate::git::{DiffLine, FileDiff, LineKind};
use crate::highlight::DiffSyntax;
use crate::theme::{alpha, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, Sense, Stroke};
use std::collections::BTreeSet;
use std::hash::Hash;
use std::sync::Arc;

const LINE_H: f32 = 18.0;

/// One row of the split view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// A line across both columns (hunk header).
    Full(usize),
    /// Old line (left) and new line (right), indices into `FileDiff::lines`.
    Pair(Option<usize>, Option<usize>),
}

/// Rows for the diff's lines. Context lines (and "\ No newline" after them) sit on both sides;
/// a block of removed lines and the added lines right after it are paired in order, each
/// "\ No newline" staying on the side of the line it belongs to.
pub fn pair_rows(lines: &[DiffLine]) -> Vec<Row> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        match lines[i].kind {
            LineKind::Hunk => {
                rows.push(Row::Full(i));
                i += 1;
            }
            LineKind::Context | LineKind::Meta => {
                rows.push(Row::Pair(Some(i), Some(i)));
                i += 1;
            }
            LineKind::Removed | LineKind::Added => {
                let (mut left, mut right) = (Vec::new(), Vec::new());
                while i < lines.len() {
                    match lines[i].kind {
                        LineKind::Removed if right.is_empty() => left.push(i),
                        LineKind::Added => right.push(i),
                        // "\ No newline at end of file" belongs to the line before it
                        LineKind::Meta if lines[i - 1].kind == LineKind::Added => right.push(i),
                        LineKind::Meta if lines[i - 1].kind == LineKind::Removed => left.push(i),
                        _ => break,
                    }
                    i += 1;
                }
                for k in 0..left.len().max(right.len()) {
                    rows.push(Row::Pair(left.get(k).copied(), right.get(k).copied()));
                }
            }
        }
    }
    rows
}

/// Row of every line (`usize::MAX` for none).
pub fn row_of_lines(rows: &[Row], n: usize) -> Vec<usize> {
    let mut out = vec![usize::MAX; n];
    for (r, row) in rows.iter().enumerate() {
        match *row {
            Row::Full(i) => out[i] = r,
            Row::Pair(a, b) => {
                for i in [a, b].into_iter().flatten() {
                    if out[i] == usize::MAX {
                        out[i] = r;
                    }
                }
            }
        }
    }
    out
}

/// Changed lines in rows `a..=b` (either order): removed lines of the left column and / or
/// added lines of the right one.
pub fn select_rows(
    rows: &[Row],
    lines: &[DiffLine],
    a: usize,
    b: usize,
    left: bool,
    right: bool,
) -> Vec<usize> {
    let (lo, hi) = (a.min(b), a.max(b).min(rows.len().saturating_sub(1)));
    let mut out = Vec::new();
    for row in rows.iter().take(hi + 1).skip(lo) {
        if let Row::Pair(l, r) = *row {
            if let Some(i) = l.filter(|&i| left && lines[i].kind == LineKind::Removed) {
                out.push(i);
            }
            if let Some(i) = r.filter(|&i| right && lines[i].kind == LineKind::Added) {
                out.push(i);
            }
        }
    }
    out
}

/// Shift-click from the anchor line to `to`: the rows between them, on the anchor's column
/// when both are on the same side, on both columns otherwise.
pub fn select_between(
    rows: &[Row],
    row_of: &[usize],
    lines: &[DiffLine],
    anchor: usize,
    to: usize,
) -> Vec<usize> {
    let (Some(&ra), Some(&rb)) = (row_of.get(anchor), row_of.get(to)) else {
        return Vec::new();
    };
    if ra == usize::MAX || rb == usize::MAX {
        return Vec::new();
    }
    let (al, bl) = (
        lines[anchor].kind == LineKind::Removed,
        lines[to].kind == LineKind::Removed,
    );
    select_rows(rows, lines, ra, rb, al || bl, !al || !bl)
}

/// Line selection of a working-copy diff (the tab's line staging state).
pub struct Staging<'a> {
    pub mode: Partial,
    pub line_sel: &'a mut BTreeSet<usize>,
    pub anchor: &'a mut Option<usize>,
    pub dragging: &'a mut bool,
}

struct Rows {
    sig: u64,
    rows: Vec<Row>,
    row_of: Vec<usize>,
}

/// The split view. Returns a clicked hunk button (hunk index, operation).
pub fn show(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    diff: &FileDiff,
    syn: Option<&DiffSyntax>,
    mut staging: Option<Staging>,
) -> Option<(usize, PartialOp)> {
    let pl = pal(ui);
    let salt = format!("{id_salt:?}");
    let rows_id = egui::Id::unique(("split_rows", &salt));
    let cached: Option<Arc<Rows>> = ui
        .data(|d| d.get_temp::<Arc<Rows>>(rows_id))
        .filter(|r| r.sig == diff.sig && r.row_of.len() == diff.lines.len());
    let rows = cached.unwrap_or_else(|| {
        let rows = pair_rows(&diff.lines);
        let row_of = row_of_lines(&rows, diff.lines.len());
        let r = Arc::new(Rows {
            sig: diff.sig,
            rows,
            row_of,
        });
        ui.data_mut(|d| d.insert_temp(rows_id, r.clone()));
        r
    });

    let font = FontId::monospace(12.5);
    let look = Look::new(pl, font.clone());
    let char_w = ui
        .painter()
        .layout_no_wrap("M".into(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let num_w = char_w * 5.0 + 14.0;
    let max_cols = diff
        .lines
        .iter()
        .map(|l| codeline::columns(&l.text, look.tab))
        .max()
        .unwrap_or(0);
    let text_w = char_w * (max_cols as f32 + 3.0);
    let col_w = ((ui.available_width() - 1.0) / 2.0).floor().max(80.0);
    let text_area = (col_w - num_w - 6.0).max(20.0);
    let max_hx = (text_w - text_area).max(0.0);
    let hx_id = egui::Id::unique(("split_hx", &salt));
    let mut hx = ui
        .data(|d| d.get_temp::<f32>(hx_id))
        .unwrap_or(0.0)
        .clamp(0.0, max_hx);

    let k = if pl.dark { 1.0 } else { 0.75 };
    let add_bg = alpha(pl.green, 0.13 * k);
    let del_bg = alpha(pl.red, 0.13 * k);
    let hunk_bg = alpha(pl.blue, 0.10 * k);
    let add_gutter = alpha(pl.green, 0.22 * k);
    let del_gutter = alpha(pl.red, 0.22 * k);
    let empty_bg = alpha(pl.surface0, if pl.dark { 0.55 } else { 0.7 });
    let sel_bg = alpha(pl.accent, if pl.dark { 0.30 } else { 0.22 });

    let pointer_down = ui.input(|i| i.pointer.primary_down());
    let shift = ui.input(|i| i.modifiers.shift);
    if let Some(st) = staging.as_mut() {
        if !pointer_down {
            *st.dragging = false;
        }
    }
    let bar_h = if max_hx > 0.0 { 10.0 } else { 0.0 };
    let n = rows.rows.len() + usize::from(diff.truncated);
    let mut pending = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    let out = egui::ScrollArea::vertical()
        .id_salt(("split", &salt))
        .auto_shrink(false)
        .max_height((ui.available_height() - bar_h).max(LINE_H))
        .show_rows(ui, LINE_H, n, |ui, range| {
            let width = ui.available_width();
            for r in range {
                let (rect, _) = ui.allocate_exact_size(vec2(width, LINE_H), Sense::hover());
                let painter = ui.painter();
                let Some(row) = rows.rows.get(r).copied() else {
                    painter.text(
                        pos2(rect.left() + num_w, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "… diff truncated (too large) — stage the whole file",
                        font.clone(),
                        pl.faint,
                    );
                    continue;
                };
                let (li, ri) = match row {
                    Row::Full(i) => {
                        painter.rect_filled(rect, 0.0, hunk_bg);
                        painter.with_clip_rect(rect).text(
                            pos2(rect.left() + num_w, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &diff.lines[i].text,
                            font.clone(),
                            pl.blue,
                        );
                        if let Some(st) = &staging {
                            if let Some(h) = diff.hunks.iter().position(|h| h.header == i) {
                                if let Some(op) = hunk_buttons(ui, rect, i, st.mode) {
                                    pending = Some((h, op));
                                }
                            }
                        }
                        continue;
                    }
                    Row::Pair(l, r) => (l, r),
                };
                let left = Rect::from_min_size(rect.min, vec2(col_w, LINE_H));
                let right = Rect::from_min_max(pos2(left.right() + 1.0, rect.top()), rect.max);
                for (cell, idx, is_left) in [(left, li, true), (right, ri, false)] {
                    let Some(i) = idx else {
                        ui.painter().rect_filled(cell, 0.0, empty_bg);
                        continue;
                    };
                    let line = &diff.lines[i];
                    let changed = if is_left {
                        line.kind == LineKind::Removed
                    } else {
                        line.kind == LineKind::Added
                    };
                    let resp = match staging.as_ref() {
                        Some(_) if changed => Some(ui.interact(
                            cell,
                            ui.scope_id().with(("split_cell", r, is_left)),
                            Sense::click_and_drag(),
                        )),
                        _ => None,
                    };
                    if let (Some(st), Some(resp)) = (staging.as_mut(), &resp) {
                        if resp.drag_started() {
                            if !shift {
                                st.line_sel.clear();
                            }
                            *st.anchor = Some(i);
                            *st.dragging = true;
                            st.line_sel.insert(i);
                        } else if resp.clicked() {
                            if shift {
                                if let Some(a) = *st.anchor {
                                    st.line_sel.extend(select_between(
                                        &rows.rows,
                                        &rows.row_of,
                                        &diff.lines,
                                        a,
                                        i,
                                    ));
                                }
                            } else if !st.line_sel.remove(&i) {
                                st.line_sel.insert(i);
                            }
                            *st.anchor = Some(i);
                        }
                    }
                    let is_sel = staging.as_ref().is_some_and(|s| s.line_sel.contains(&i));
                    let hovered = resp.as_ref().is_some_and(|r| r.hovered());
                    let painter = ui.painter();
                    if changed {
                        painter.rect_filled(cell, 0.0, if is_left { del_bg } else { add_bg });
                    }
                    if is_sel {
                        painter.rect_filled(cell, 0.0, sel_bg);
                    } else if hovered {
                        painter.rect_filled(cell, 0.0, pl.accent.gamma_multiply(0.12));
                    }
                    let g = Rect::from_min_size(cell.min, vec2(num_w - 6.0, LINE_H));
                    painter.rect_filled(
                        g,
                        0.0,
                        match (changed, is_left) {
                            (true, true) => del_gutter,
                            (true, false) => add_gutter,
                            _ => pl.stripe,
                        },
                    );
                    if is_sel {
                        painter.rect_filled(
                            Rect::from_min_size(cell.min, vec2(3.0, LINE_H)),
                            0.0,
                            pl.accent,
                        );
                    } else if hovered {
                        painter.line_segment(
                            [
                                cell.left_top() + vec2(1.5, 2.0),
                                cell.left_bottom() + vec2(1.5, -2.0),
                            ],
                            Stroke::new(2.0, pl.accent.gamma_multiply(0.6)),
                        );
                    }
                    let no = if is_left { line.old_no } else { line.new_no };
                    if let Some(no) = no.filter(|_| line.kind != LineKind::Meta) {
                        painter.text(
                            pos2(cell.left() + num_w - 12.0, cell.center().y),
                            egui::Align2::RIGHT_CENTER,
                            no.to_string(),
                            font.clone(),
                            pl.faint,
                        );
                    }
                    let text_rect =
                        Rect::from_min_max(pos2(cell.left() + num_w, cell.top()), cell.max);
                    let clip = painter.with_clip_rect(text_rect.intersect(painter.clip_rect()));
                    if line.kind == LineKind::Meta {
                        clip.text(
                            pos2(text_rect.left() - hx, cell.center().y),
                            egui::Align2::LEFT_CENTER,
                            &line.text,
                            font.clone(),
                            pl.faint,
                        );
                        continue;
                    }
                    codeline::paint(
                        &clip,
                        cell,
                        text_rect.left() - hx,
                        &codeline::Line {
                            prefix: "",
                            text: &line.text,
                            cr: line.raw.ends_with(b"\r"),
                            words: diff.words.get(i).map_or(&[], |w| &w[..]),
                            word_fill: if is_left {
                                look.del_word
                            } else {
                                look.add_word
                            },
                            spans: syn.and_then(|s| s.line(i)),
                            base: pl.text,
                        },
                        &look,
                    );
                }
                // dragging over rows extends the selection on the anchor's column
                if let Some(st) = staging.as_mut() {
                    if *st.dragging && pointer_down && ui.rect_contains_pointer(rect) {
                        if let Some(a) = *st.anchor {
                            let left_side = diff.lines[a].kind == LineKind::Removed;
                            let from = rows.row_of.get(a).copied().unwrap_or(r);
                            st.line_sel.extend(select_rows(
                                &rows.rows,
                                &diff.lines,
                                from,
                                r,
                                left_side,
                                !left_side,
                            ));
                        }
                    }
                }
                ui.painter().line_segment(
                    [
                        pos2(left.right() + 0.5, rect.top()),
                        pos2(left.right() + 0.5, rect.bottom()),
                    ],
                    Stroke::new(1.0, pl.border_strong),
                );
            }
        });

    // shared horizontal offset: trackpad / shift+wheel over the diff, or the bar below
    let area = out.inner_rect;
    if max_hx > 0.0 {
        if ui.rect_contains_pointer(area) {
            let dx = ui.input(|i| i.smooth_scroll_delta.x);
            hx = (hx - dx).clamp(0.0, max_hx);
        }
        let (bar, resp) =
            ui.allocate_exact_size(vec2(area.width(), bar_h), Sense::click_and_drag());
        let track = Rect::from_min_max(
            pos2(bar.left() + 2.0, bar.top() + 3.0),
            pos2(bar.right() - 2.0, bar.bottom() - 1.0),
        );
        let frac = (text_area / text_w).clamp(0.05, 1.0);
        let thumb_w = (track.width() * frac).max(24.0);
        let room = (track.width() - thumb_w).max(1.0);
        if resp.dragged() {
            hx = (hx + resp.drag_delta().x * max_hx / room).clamp(0.0, max_hx);
        } else if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                hx = ((p.x - track.left() - thumb_w / 2.0) / room * max_hx).clamp(0.0, max_hx);
            }
        }
        let x0 = track.left() + room * (hx / max_hx);
        let painter = ui.painter();
        painter.rect_filled(track, 3.0, alpha(pl.surface1, 0.5));
        painter.rect_filled(
            Rect::from_min_size(pos2(x0, track.top()), vec2(thumb_w, track.height())),
            3.0,
            if resp.hovered() || resp.dragged() {
                pl.surface2
            } else {
                pl.surface1
            },
        );
    }
    ui.data_mut(|d| d.insert_temp(hx_id, hx));
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(kind: LineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
            raw: text.as_bytes().to_vec(),
        }
    }

    use LineKind::{Added as A, Context as C, Hunk as H, Meta as M, Removed as R};

    #[test]
    fn pairs_blocks_and_pads_the_shorter_side() {
        let lines = vec![
            l(H, "@@ -1,6 +1,6 @@"), // 0
            l(C, "a"),               // 1
            l(R, "b"),               // 2
            l(R, "c"),               // 3
            l(A, "B"),               // 4
            l(C, "d"),               // 5
            l(A, "new"),             // 6
            l(A, "new2"),            // 7
            l(R, "gone"),            // 8  (removed after added: a new block)
            l(C, "e"),               // 9
        ];
        let rows = pair_rows(&lines);
        use Row::{Full, Pair};
        assert_eq!(
            rows,
            vec![
                Full(0),
                Pair(Some(1), Some(1)),
                Pair(Some(2), Some(4)),
                Pair(Some(3), None),
                Pair(Some(5), Some(5)),
                Pair(None, Some(6)),
                Pair(None, Some(7)),
                Pair(Some(8), None),
                Pair(Some(9), Some(9)),
            ]
        );
        let row_of = row_of_lines(&rows, lines.len());
        assert_eq!(row_of, vec![0, 1, 2, 3, 2, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn no_newline_markers_stay_with_their_line() {
        // last line changed and gained a final newline
        let lines = vec![
            l(H, "@@"),
            l(R, "last"),
            l(M, "\\ No newline at end of file"),
            l(A, "last!"),
        ];
        assert_eq!(
            pair_rows(&lines),
            vec![
                Row::Full(0),
                Row::Pair(Some(1), Some(3)),
                Row::Pair(Some(2), None)
            ]
        );
        // both sides lack it: on the new side
        let lines = vec![
            l(H, "@@"),
            l(R, "a"),
            l(A, "b"),
            l(M, "\\ No newline at end of file"),
        ];
        assert_eq!(
            pair_rows(&lines),
            vec![
                Row::Full(0),
                Row::Pair(Some(1), Some(2)),
                Row::Pair(None, Some(3))
            ]
        );
        // after a context line: both columns
        let lines = vec![l(H, "@@"), l(C, "a"), l(M, "\\ No newline at end of file")];
        assert_eq!(pair_rows(&lines)[2], Row::Pair(Some(2), Some(2)));
    }

    #[test]
    fn selections_map_onto_the_unified_line_indices() {
        let lines = vec![
            l(H, "@@"),
            l(R, "b"),
            l(R, "c"),
            l(A, "B"),
            l(A, "C"),
            l(C, "d"),
            l(R, "e"),
            l(A, "E"),
        ];
        let rows = pair_rows(&lines);
        let row_of = row_of_lines(&rows, lines.len());
        // dragging down the left column over every row: the removed lines only
        assert_eq!(
            select_rows(&rows, &lines, 0, rows.len() - 1, true, false),
            [1, 2, 6]
        );
        // the right column: the added lines only
        assert_eq!(
            select_rows(&rows, &lines, rows.len() - 1, 0, false, true),
            [3, 4, 7]
        );
        // shift-click on the same column
        assert_eq!(select_between(&rows, &row_of, &lines, 1, 2), [1, 2]);
        assert_eq!(select_between(&rows, &row_of, &lines, 3, 7), [3, 4, 7]);
        // shift-click across the columns: both sides of the rows in between
        assert_eq!(select_between(&rows, &row_of, &lines, 1, 4), [1, 3, 2, 4]);
        // the picked indices build the same patch as picking them in the unified view
        let fd = FileDiff {
            lines: lines.clone(),
            hunks: vec![crate::git::Hunk {
                header: 0,
                end: lines.len(),
                old_start: 1,
                new_start: 1,
            }],
            old_path: b"f".to_vec(),
            new_path: b"f".to_vec(),
            ..Default::default()
        };
        let picked: BTreeSet<usize> = select_rows(&rows, &lines, 1, 1, true, true)
            .into_iter()
            .collect();
        assert_eq!(picked, BTreeSet::from([1, 3]));
        let patch = fd
            .build_patch(&[0], &|i| picked.contains(&i), false)
            .unwrap();
        let body = String::from_utf8(patch).unwrap();
        assert!(
            body.ends_with("@@ -1,4 +1,4 @@\n-b\n c\n+B\n d\n e\n"),
            "{body}"
        );
    }
}
