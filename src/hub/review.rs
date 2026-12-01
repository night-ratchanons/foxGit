//! Inline review on a pull request's Files tab: the patch with old / new line numbers, review
//! threads under the lines they're about (reply, resolve / unresolve), a new comment on any line
//! (hover → ＋), outdated threads per file, and the prompt for ✨ Address review with an agent.

use super::{ago, MAX_PATCH_LINES};
use crate::github::{PullFile, Thread};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, RichText, Sense, Stroke};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct ReviewState {
    /// New comment being written on (path, side, line).
    composing: Option<(String, String, u64)>,
    draft: String,
    /// Reply being written, per thread.
    replies: HashMap<String, String>,
    /// Resolved threads opened anyway.
    show_resolved: HashSet<String>,
}

impl ReviewState {
    /// After a comment / reply was sent.
    pub(super) fn clear(&mut self) {
        self.composing = None;
        self.draft.clear();
        self.replies.clear();
    }
}

pub(super) enum ReviewTodo {
    Comment {
        path: String,
        side: String,
        line: u64,
        body: String,
    },
    Reply {
        comment: u64,
        body: String,
    },
    Resolve {
        thread: String,
        resolve: bool,
    },
}

/// One line of a unified diff with its line numbers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PatchLine<'a> {
    pub text: &'a str,
    pub old: Option<u64>,
    pub new: Option<u64>,
}

/// Number the lines of a patch (`@@ -a,b +c,d @@` hunks).
pub(super) fn annotate(patch: &str) -> Vec<PatchLine<'_>> {
    let (mut old, mut new) = (0u64, 0u64);
    patch
        .lines()
        .map(|l| {
            if l.starts_with("@@") {
                let mut it = l.split_whitespace().skip(1);
                let start = |s: Option<&str>| {
                    s.and_then(|s| s.get(1..))
                        .and_then(|s| s.split(',').next())
                        .and_then(|n| n.parse::<u64>().ok())
                        .unwrap_or(1)
                };
                old = start(it.next());
                new = start(it.next());
                PatchLine {
                    text: l,
                    old: None,
                    new: None,
                }
            } else if l.starts_with('+') {
                new += 1;
                PatchLine {
                    text: l,
                    old: None,
                    new: Some(new - 1),
                }
            } else if l.starts_with('-') {
                old += 1;
                PatchLine {
                    text: l,
                    old: Some(old - 1),
                    new: None,
                }
            } else if l.starts_with('\\') {
                PatchLine {
                    text: l,
                    old: None,
                    new: None,
                }
            } else {
                old += 1;
                new += 1;
                PatchLine {
                    text: l,
                    old: Some(old - 1),
                    new: Some(new - 1),
                }
            }
        })
        .collect()
}

/// Threads anchored on this line: new-side threads on its new number, old-side on its old one.
fn anchored<'t>(threads: &'t [Thread], path: &str, l: &PatchLine) -> Vec<&'t Thread> {
    threads
        .iter()
        .filter(|t| t.path == path && t.line.is_some())
        .filter(|t| match t.side.as_str() {
            "LEFT" => l.old.is_some() && t.line == l.old && l.new.is_none(),
            _ => l.new.is_some() && t.line == l.new,
        })
        .collect()
}

/// The Files tab with inline review.
pub(super) fn files_view(
    ui: &mut egui::Ui,
    files: &[PullFile],
    threads: &[Thread],
    open: &mut HashMap<String, bool>,
    st: &mut ReviewState,
    can_comment: bool,
) -> Vec<ReviewTodo> {
    let p = pal(ui);
    let mut out = Vec::new();
    if files.is_empty() {
        ui.label(RichText::new("No changed files reported.").color(p.faint));
        return out;
    }
    egui::ScrollArea::both()
        .id_salt("pr_files")
        .auto_shrink(false)
        .show(ui, |ui| {
            for f in files {
                let file_threads: Vec<&Thread> =
                    threads.iter().filter(|t| t.path == f.filename).collect();
                let unresolved = file_threads.iter().filter(|t| !t.resolved).count();
                let is_open = *open
                    .entry(f.filename.clone())
                    .or_insert(files.len() <= 8 || unresolved > 0);
                let (rect, resp) = ui.allocate_exact_size(
                    vec2(ui.available_width().max(400.0), 30.0),
                    Sense::click(),
                );
                let painter = ui.painter();
                painter.rect_filled(
                    rect,
                    6.0,
                    if resp.hovered() {
                        p.surface1
                    } else {
                        p.surface0
                    },
                );
                theme::paint_caret(
                    painter,
                    pos2(rect.left() + 12.0, rect.center().y),
                    is_open,
                    p.subtext,
                );
                let (letter, c) = match f.status.as_str() {
                    "added" => ("A", p.green),
                    "removed" => ("D", p.red),
                    "renamed" => ("R", p.blue),
                    _ => ("M", p.yellow),
                };
                painter.text(
                    pos2(rect.left() + 26.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    letter,
                    FontId::monospace(12.0),
                    c,
                );
                painter.text(
                    pos2(rect.left() + 42.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &f.filename,
                    FontId::monospace(12.5),
                    p.text_strong,
                );
                let mut right = format!("+{}  −{}", f.additions, f.deletions);
                if !file_threads.is_empty() {
                    right = format!("💬 {}   {right}", file_threads.len());
                }
                painter.text(
                    pos2(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    right,
                    FontId::monospace(12.0),
                    if unresolved > 0 { p.yellow } else { p.subtext },
                );
                if resp.clicked() {
                    open.insert(f.filename.clone(), !is_open);
                }
                if is_open {
                    match &f.patch {
                        Some(patch) => {
                            // threads whose line isn't in the diff any more
                            let outdated: Vec<&Thread> = file_threads
                                .iter()
                                .copied()
                                .filter(|t| t.line.is_none())
                                .collect();
                            if !outdated.is_empty() {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Outdated comments ({})",
                                        outdated.len()
                                    ))
                                    .small()
                                    .color(p.faint),
                                );
                                for t in outdated {
                                    thread_card(ui, t, st, &mut out);
                                }
                            }
                            patch_lines(ui, &f.filename, patch, threads, st, can_comment, &mut out);
                        }
                        None => {
                            ui.label(
                                RichText::new("  (no text diff — binary or too large)")
                                    .small()
                                    .color(p.faint),
                            );
                        }
                    }
                }
                ui.add_space(6.0);
            }
        });
    out
}

fn patch_lines(
    ui: &mut egui::Ui,
    path: &str,
    patch: &str,
    threads: &[Thread],
    st: &mut ReviewState,
    can_comment: bool,
    out: &mut Vec<ReviewTodo>,
) {
    let p = pal(ui);
    let font = FontId::monospace(12.5);
    let h = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
    let char_w = ui
        .painter()
        .layout_no_wrap("8".into(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let num_w = char_w * 5.0;
    let lines = annotate(patch);
    for (i, l) in lines.iter().enumerate() {
        if i >= MAX_PATCH_LINES {
            ui.label(
                RichText::new(format!(
                    "  … {} more lines — open on GitHub",
                    lines.len() - i
                ))
                .small()
                .color(p.faint),
            );
            break;
        }
        let t = l.text;
        let (bg, fg) = if t.starts_with("@@") {
            (theme::alpha(p.blue, 0.10), p.blue)
        } else if t.starts_with('+') {
            (theme::alpha(p.green, 0.13), p.text)
        } else if t.starts_with('-') {
            (theme::alpha(p.red, 0.13), p.text)
        } else {
            (Color32::TRANSPARENT, p.text)
        };
        let g = ui
            .painter()
            .layout_no_wrap(t.replace('\t', "    "), font.clone(), fg);
        let w = (g.size().x + num_w * 2.0 + 40.0).max(ui.available_width());
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let painter = ui.painter();
        if bg != Color32::TRANSPARENT {
            painter.rect_filled(rect, 0.0, bg);
        }
        let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
        painter.text(
            pos2(rect.left() + 18.0 + num_w, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            num(l.old),
            font.clone(),
            p.faint,
        );
        painter.text(
            pos2(rect.left() + 22.0 + num_w * 2.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            num(l.new),
            font.clone(),
            p.faint,
        );
        painter.galley(
            pos2(rect.left() + 30.0 + num_w * 2.0, rect.top() + 1.0),
            g,
            fg,
        );
        // ＋ on hover: comment on this line
        let target = match (l.old, l.new) {
            (_, Some(n)) => Some(("RIGHT", n)),
            (Some(o), None) => Some(("LEFT", o)),
            _ => None,
        };
        if let (true, Some((side, n))) = (can_comment, target) {
            if resp.hovered() {
                let b = egui::Rect::from_center_size(
                    pos2(rect.left() + 9.0, rect.center().y),
                    vec2(15.0, h - 2.0),
                );
                let r = ui.interact(b, ui.scope_id().with(("cmt", path, i)), Sense::click());
                ui.painter().rect_filled(b, 3.0, p.accent);
                ui.painter().text(
                    b.center(),
                    egui::Align2::CENTER_CENTER,
                    "+",
                    FontId::proportional(13.0),
                    p.on_accent,
                );
                if r.on_hover_text("Comment on this line").clicked() {
                    st.composing = Some((path.to_string(), side.to_string(), n));
                    st.draft.clear();
                }
            }
        }
        for t in anchored(threads, path, l) {
            thread_card(ui, t, st, out);
        }
        if let Some((cp, cs, cn)) = &st.composing {
            if cp == path && target.is_some_and(|(s, n)| s == cs && n == *cn) {
                let (cs, cn) = (cs.clone(), *cn);
                card(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Comment on line {cn}"))
                            .small()
                            .color(p.faint),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut st.draft)
                            .hint_text("Leave a comment (Markdown)")
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .request_focus();
                    ui.horizontal(|ui| {
                        if theme::primary_button(ui, "Comment", !st.draft.trim().is_empty())
                            .clicked()
                        {
                            out.push(ReviewTodo::Comment {
                                path: path.to_string(),
                                side: cs.clone(),
                                line: cn,
                                body: st.draft.trim().to_string(),
                            });
                        }
                        if ui.button("Cancel").clicked() {
                            st.composing = None;
                        }
                    });
                });
            }
        }
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = pal(ui);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(p.surface0)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .outer_margin(egui::Margin {
            left: 36,
            right: 12,
            top: 0,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_max_width(760.0);
            add(ui);
        });
}

fn thread_card(ui: &mut egui::Ui, t: &Thread, st: &mut ReviewState, out: &mut Vec<ReviewTodo>) {
    let p = pal(ui);
    if t.resolved && !st.show_resolved.contains(&t.id) {
        ui.horizontal(|ui| {
            ui.add_space(36.0);
            let who = t.comments.first().map(|c| c.author.as_str()).unwrap_or("");
            if ui
                .link(
                    RichText::new(format!(
                        "✔ Resolved conversation · {who} · {} comment(s)",
                        t.comments.len()
                    ))
                    .small()
                    .color(p.faint),
                )
                .clicked()
            {
                st.show_resolved.insert(t.id.clone());
            }
        });
        return;
    }
    card(ui, |ui| {
        for c in &t.comments {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                theme::paint_avatar(ui.painter(), r.center(), 9.0, &c.author);
                ui.label(RichText::new(&c.author).strong().color(p.text_strong));
                ui.label(RichText::new(ago(&c.created)).small().color(p.faint));
            });
            crate::markdown::show(ui, &c.body);
            ui.add_space(4.0);
        }
        let reply = st.replies.entry(t.id.clone()).or_default();
        ui.add(
            egui::TextEdit::multiline(reply)
                .hint_text("Reply…")
                .desired_rows(1)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if !reply.trim().is_empty() {
                if let Some(first) = t.comments.first() {
                    if theme::primary_button(ui, "Reply", true).clicked() {
                        out.push(ReviewTodo::Reply {
                            comment: first.id,
                            body: reply.trim().to_string(),
                        });
                    }
                }
            }
            let label = if t.resolved {
                "Unresolve"
            } else {
                "Resolve conversation"
            };
            if ui.button(label).clicked() {
                out.push(ReviewTodo::Resolve {
                    thread: t.id.clone(),
                    resolve: !t.resolved,
                });
            }
            if t.outdated {
                ui.label(RichText::new("outdated").small().color(p.faint));
            }
        });
    });
}

/// "N unresolved conversations" with each one's place and first words (Conversation tab).
/// Returns the file to show when one is clicked.
pub(super) fn summary(ui: &mut egui::Ui, threads: &[Thread]) -> Option<String> {
    let p = pal(ui);
    let open: Vec<&Thread> = threads.iter().filter(|t| !t.resolved).collect();
    if open.is_empty() {
        return None;
    }
    let mut show = None;
    egui::Frame::new()
        .fill(theme::alpha(p.yellow, 0.08))
        .stroke(Stroke::new(1.0, theme::alpha(p.yellow, 0.35)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "💬 {} unresolved review conversation(s)",
                    open.len()
                ))
                .strong()
                .color(p.yellow),
            );
            for t in open.iter().take(8) {
                let first = t.comments.first();
                let text: String = first
                    .map(|c| {
                        c.body
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(90)
                            .collect()
                    })
                    .unwrap_or_default();
                let place = match t.line.or(t.original_line) {
                    Some(n) => format!("{}:{n}", t.path),
                    None => t.path.clone(),
                };
                ui.horizontal(|ui| {
                    if ui.link(RichText::new(place).monospace().small()).clicked() {
                        show = Some(t.path.clone());
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} — {text}",
                            first.map(|c| c.author.as_str()).unwrap_or("")
                        ))
                        .small()
                        .color(p.subtext),
                    );
                });
            }
        });
    ui.add_space(6.0);
    show
}

/// The first message of an agent chat that works through the unresolved review comments.
pub(super) fn address_prompt(number: u64, title: &str, head: &str, threads: &[Thread]) -> String {
    let mut s = format!(
        "Address the review comments on pull request #{number} \"{title}\" (branch `{head}`). \
         For each one, change the code, or say why it should stay as it is.\n"
    );
    for (i, t) in threads.iter().filter(|t| !t.resolved).enumerate() {
        let place = match t.line.or(t.original_line) {
            Some(n) => format!("{}:{n}", t.path),
            None => t.path.clone(),
        };
        s.push_str(&format!("\n{}. {place}\n", i + 1));
        for c in &t.comments {
            let body = c.body.trim().replace('\n', "\n   ");
            s.push_str(&format!("   {}: {body}\n", c.author));
        }
    }
    s.push_str("\nWhen you're done, list what you did for each comment (by number).");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(path: &str, line: Option<u64>, side: &str, resolved: bool) -> Thread {
        Thread {
            id: format!("T{path}{line:?}"),
            resolved,
            outdated: line.is_none(),
            path: path.into(),
            line,
            original_line: Some(3),
            side: side.into(),
            comments: vec![crate::github::ThreadComment {
                id: 7,
                author: "mali".into(),
                body: "Use the locale\nplease".into(),
                created: String::new(),
            }],
        }
    }

    #[test]
    fn numbers_patch_lines() {
        let patch = "@@ -10,3 +10,4 @@ fn x()\n context\n-old\n+new\n+more\n\\ No newline at end of file\n@@ -40 +41 @@\n-a\n+b";
        let l = annotate(patch);
        assert_eq!((l[1].old, l[1].new), (Some(10), Some(10)));
        assert_eq!((l[2].old, l[2].new), (Some(11), None));
        assert_eq!((l[3].old, l[3].new), (None, Some(11)));
        assert_eq!((l[4].old, l[4].new), (None, Some(12)));
        assert_eq!((l[5].old, l[5].new), (None, None));
        assert_eq!((l[7].old, l[8].new), (Some(40), Some(41)));
    }

    #[test]
    fn threads_sit_on_their_side() {
        let patch = "@@ -1,2 +1,2 @@\n-old\n+new\n same";
        let l = annotate(patch);
        let ts = vec![
            thread("a.rs", Some(1), "RIGHT", false),
            thread("a.rs", Some(1), "LEFT", false),
            thread("a.rs", Some(2), "RIGHT", false),
            thread("b.rs", Some(1), "RIGHT", false),
            thread("a.rs", None, "RIGHT", false),
        ];
        let at = |i: usize| anchored(&ts, "a.rs", &l[i]).len();
        assert_eq!(at(1), 1, "old line 1: the LEFT thread");
        assert_eq!(at(2), 1, "new line 1: the RIGHT thread");
        assert_eq!(at(3), 1, "context line: new 2");
    }

    #[test]
    fn address_prompt_lists_open_threads() {
        let ts = vec![
            thread("src/price.js", Some(4), "RIGHT", false),
            thread("src/old.js", None, "RIGHT", true),
        ];
        let p = address_prompt(14, "Prices", "feature/currency", &ts);
        assert!(p.contains("#14 \"Prices\" (branch `feature/currency`)"));
        assert!(p.contains("1. src/price.js:4\n   mali: Use the locale\n   please"));
        assert!(!p.contains("old.js"), "resolved ones are left out");
    }
}
