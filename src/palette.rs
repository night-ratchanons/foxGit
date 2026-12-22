//! Command palette (⌘K / ⇧⌘P): fuzzy search over everything you can do — switch project or mode,
//! git actions, check out a branch, run a script, start an agent, open settings …

use crate::app::View;
use crate::theme::pal;
use eframe::egui;
use egui::{pos2, vec2, FontId, RichText, Sense};

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// New chat in that project (its New chat page).
    NewChatIn(std::path::PathBuf),
    /// New chat in that project with this in its box (what was typed in the jump bar).
    AskIn(std::path::PathBuf, String),
    SelectTab(usize),
    OpenProject(String),
    Projects,
    View(View),
    Fetch,
    Pull,
    Push,
    NewBranch,
    Stash,
    Checkout(String),
    Run(String, String),
    NewTerminal,
    NewAgent,
    NewPr,
    Actions,
    Releases,
    CleanupBranches,
    Undo,
    UndoHistory,
    Console,
    AiMessage,
    Settings,
    ToggleTheme,
    OpenEditor,
    OpenTerminalApp,
    Reveal,
    Dashboard,
    /// Projects → Inbox → ClickUp.
    ClickUp,
    Compare,
    /// Submodule / LFS / sparse commands (repotools.rs).
    Tool(crate::repotools::PaletteCmd),
    /// Stash / .gitignore / patch / custom action commands (`crate::wc`).
    Wc(crate::wc::WcAction),
    /// The shell's places: Home, the Tasks page, New workspace.
    Home,
    Tasks,
    NewWorkspace,
    /// A workspace: an agent chat (repository, chat) or a project's main checkout.
    OpenChat(std::path::PathBuf, u64),
    OpenMain(std::path::PathBuf),
    /// A file of the current project (quick edit).
    OpenFile(std::path::PathBuf, String),
    /// A GitHub pull request / issue from the inbox (`owner/name`, number, is a PR).
    OpenItem(String, u64, bool),
    /// A message in a chat that's there (repository, chat, log line, the query): the chat
    /// with its find bar on the query.
    ChatLine(std::path::PathBuf, u64, usize, String),
    /// A message in a discarded chat (archive key, log line, the query): its transcript.
    ArchivedChat(String, usize, String),
}

#[derive(Clone)]
pub struct Item {
    pub group: &'static str,
    pub label: String,
    pub hint: String,
    pub cmd: Cmd,
    /// Listed only once something is typed (files: too many to show by default).
    pub typed: bool,
    /// Found by its own search (chat messages): listed with this score, not fuzzy-matched.
    pub rank: Option<i32>,
    /// Bytes of `label` to mark (the match in a chat message).
    pub mark: Option<std::ops::Range<usize>>,
}

impl Item {
    pub fn new(group: &'static str, label: impl Into<String>, cmd: Cmd) -> Self {
        Item {
            group,
            label: label.into(),
            hint: String::new(),
            cmd,
            typed: false,
            rank: None,
            mark: None,
        }
    }

    /// Already matched by its own search: listed with score `rank`, `mark` of its label
    /// marked.
    pub fn found(mut self, rank: i32, mark: std::ops::Range<usize>) -> Self {
        self.rank = Some(rank);
        self.mark = Some(mark);
        self.typed = true;
        self
    }

    /// Only listed when something is typed.
    pub fn typed(mut self) -> Self {
        self.typed = true;
        self
    }

    pub fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = h.into();
        self
    }
}

/// Subsequence fuzzy score (higher is better); `None` when `q` doesn't match.
pub fn score(q: &str, text: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut s = 0;
    let mut ti = 0;
    let mut prev: Option<usize> = None;
    for qc in q.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let found = (ti..t.len()).find(|&i| t[i] == qc)?;
        // consecutive letters and word starts count more
        if prev.is_some_and(|p| p + 1 == found) {
            s += 8;
        }
        if found == 0 || !t[found - 1].is_alphanumeric() {
            s += 6;
        }
        s -= (found - ti).min(10) as i32;
        prev = Some(found);
        ti = found + 1;
    }
    // shorter labels first when equally good
    Some(s * 4 - t.len() as i32 / 4)
}

#[derive(Default)]
pub struct Palette {
    open: bool,
    query: String,
    selected: usize,
    items: Vec<Item>,
    focus: bool,
    /// Matches of the last query: (query, number of items, matches) — re-scored only when
    /// one of them changes (the file list can be long).
    cache: Option<Matches>,
}

/// (query, number of items, matches as (score, item index)).
type Matches = (String, usize, Vec<(i32, usize)>);

impl Palette {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// What's typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn open(&mut self, items: Vec<Item>) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.items = items;
        self.focus = true;
        self.cache = None;
    }

    /// Replace one group's items while open (files read on a thread arrive later).
    pub fn replace_group(&mut self, group: &str, items: Vec<Item>) {
        if self.open {
            self.items.retain(|i| i.group != group);
            self.items.extend(items);
            self.cache = None;
        }
    }

    /// Matching items, best first (cached until the query or the items change).
    fn matches(&mut self) -> Vec<(i32, usize)> {
        if let Some((q, n, m)) = &self.cache {
            if *q == self.query && *n == self.items.len() {
                return m.clone();
            }
        }
        let typed = !self.query.trim().is_empty();
        let mut matches: Vec<(i32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| typed || !it.typed)
            .filter_map(|(i, it)| {
                it.rank
                    .or_else(|| score(&self.query, &format!("{} {}", it.label, it.group)))
                    .map(|s| (s, i))
            })
            .collect();
        if typed {
            matches.sort_by_key(|m| std::cmp::Reverse(m.0));
        }
        self.cache = Some((self.query.clone(), self.items.len(), matches.clone()));
        matches
    }

    /// Dev only (`FOXGIT_DEMO=palette:<query>`): type a query.
    #[cfg(debug_assertions)]
    pub fn demo_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.focus = false;
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        if !self.open {
            return None;
        }
        let matches = self.matches();
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if down {
            self.selected = (self.selected + 1).min(matches.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        self.selected = self.selected.min(matches.len().saturating_sub(1));
        let mut picked = None;
        if enter {
            picked = matches
                .get(self.selected)
                .map(|m| self.items[m.1].cmd.clone());
        }

        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).clamp(320.0, 640.0);
        let mut close = esc;
        let area = egui::Area::new(egui::Id::unique("command_palette"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(screen.center().x - width / 2.0, screen.top() + 70.0))
            .show(ctx, |ui| {
                let p = pal(ui);
                egui::Frame::new()
                    .fill(p.raised)
                    .stroke(egui::Stroke::new(1.0, p.border_strong))
                    .corner_radius(12.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 30,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(110),
                    })
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .hint_text(
                                    "Go to a file, chat, workspace, task, branch or command…",
                                )
                                .desired_width(f32::INFINITY)
                                .font(FontId::proportional(16.0))
                                .margin(vec2(10.0, 8.0)),
                        );
                        if self.focus {
                            r.request_focus();
                            self.focus = false;
                        }
                        if r.changed() {
                            self.selected = 0;
                        }
                        ui.add_space(6.0);
                        if matches.is_empty() {
                            ui.label(RichText::new("No matches").color(p.faint));
                        }
                        let row_h = 30.0;
                        let rows = matches.len().min(400);
                        egui::ScrollArea::vertical()
                            .max_height(420.0)
                            .auto_shrink([false, true])
                            .show_rows(ui, row_h, rows, |ui, range| {
                                for k in range {
                                    let it = &self.items[matches[k].1];
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), row_h),
                                        Sense::click(),
                                    );
                                    let sel = k == self.selected;
                                    let painter = ui.painter();
                                    if sel {
                                        painter.rect_filled(rect, 7.0, p.selection);
                                    } else if resp.hovered() {
                                        painter.rect_filled(rect, 7.0, p.hover);
                                    }
                                    let right = if it.hint.is_empty() {
                                        it.group.to_string()
                                    } else {
                                        format!("{}  ·  {}", it.hint, it.group)
                                    };
                                    // the hint gets at most 45 % of the row; the label the rest
                                    let rg = painter.layout_no_wrap(
                                        right,
                                        FontId::proportional(12.0),
                                        p.faint,
                                    );
                                    let rw = rg.size().x.min(rect.width() * 0.45);
                                    let rclip = egui::Rect::from_min_max(
                                        pos2(rect.right() - 10.0 - rw, rect.top()),
                                        pos2(rect.right() - 10.0, rect.bottom()),
                                    );
                                    painter.with_clip_rect(rclip).galley(
                                        pos2(
                                            rect.right() - 10.0 - rg.size().x.min(rw),
                                            rect.center().y - rg.size().y / 2.0,
                                        ),
                                        rg,
                                        p.faint,
                                    );
                                    let lclip = egui::Rect::from_min_max(
                                        rect.min,
                                        pos2(rect.right() - 18.0 - rw, rect.bottom()),
                                    );
                                    let fg = if sel { p.sel_text } else { p.text_strong };
                                    let lg = painter.layout_job(label_job(
                                        &it.label,
                                        it.mark.clone(),
                                        fg,
                                        crate::theme::alpha(p.yellow, 0.32),
                                    ));
                                    painter.with_clip_rect(lclip).galley(
                                        pos2(
                                            rect.left() + 10.0,
                                            rect.center().y - lg.size().y / 2.0,
                                        ),
                                        lg,
                                        fg,
                                    );
                                    if resp.clicked() {
                                        picked = Some(it.cmd.clone());
                                    }
                                    if sel && (up || down) {
                                        resp.scroll_to_me(None);
                                    }
                                }
                            });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("↑↓ to move · Enter to run · Esc to close")
                                .small()
                                .color(p.faint),
                        );
                    });
            });
        if area.response.clicked_elsewhere() {
            close = true;
        }
        if picked.is_some() || close {
            self.open = false;
        }
        picked
    }
}

/// A row's label on one line, `mark` of it on a tinted background.
fn label_job(
    label: &str,
    mark: Option<std::ops::Range<usize>>,
    fg: egui::Color32,
    mark_bg: egui::Color32,
) -> egui::text::LayoutJob {
    let font = FontId::proportional(14.0);
    let plain = egui::TextFormat::simple(font.clone(), fg);
    let mut job = egui::text::LayoutJob::default();
    match mark.filter(|m| {
        m.start <= m.end
            && m.end <= label.len()
            && label.is_char_boundary(m.start)
            && label.is_char_boundary(m.end)
    }) {
        Some(m) => {
            job.append(&label[..m.start], 0.0, plain.clone());
            job.append(
                &label[m.clone()],
                0.0,
                egui::TextFormat {
                    background: mark_bg,
                    ..plain.clone()
                },
            );
            job.append(&label[m.end..], 0.0, plain);
        }
        None => job.append(label, 0.0, plain),
    }
    job.wrap.max_rows = 1;
    job
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn fuzzy_scores() {
        assert!(score("fet", "Fetch").is_some());
        assert!(score("xyz", "Fetch").is_none());
        assert!(score("nb", "New branch…").is_some());
        // a prefix beats letters scattered through a longer label
        assert!(
            score("push", "Push").unwrap() > score("push", "Pull request from a push").unwrap()
        );
        assert!(
            score("co main", "Checkout main").unwrap()
                > score("co main", "Commit to domain").unwrap_or(i32::MIN)
        );
        assert_eq!(score("", "anything"), Some(0));
    }
}
