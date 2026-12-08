//! Bisect: find the commit that introduced a bug. History → right-click a commit → Bisect →
//! Mark bad / good / skip (the first mark starts the session; the banner asks for the other
//! end). The banner above History and Changes shows the steps left and the commit being
//! tested with Good / Bad / Skip / Run command… (`git bisect run`, output in the Git console)
//! / Reset, then the first bad commit. History rows get good / bad / skipped / testing marks.
//!
//! State is read with libgit2 from `.git/BISECT_START`, `BISECT_TERMS` and `refs/bisect/*`
//! (re-read when `BISECT_LOG` or HEAD changes); every action is a `git bisect` job.

use crate::app::{Action, RepoTab, View};
use crate::git::Op;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, FontId, Rect, RichText, Stroke};
use git2::{Oid, Repository};

/// The bisect session as git has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub active: bool,
    /// The words for bad / good (`git bisect start --term-new … --term-old …`).
    pub bad_term: String,
    pub good_term: String,
    pub bad: Option<Oid>,
    pub good: Vec<Oid>,
    pub skip: Vec<Oid>,
    /// HEAD: the commit being tested.
    pub current: Option<Oid>,
    /// Commits still to tell apart (the known bad one and skipped ones not counted).
    pub left: usize,
    /// Found.
    pub first_bad: Option<Oid>,
    /// Only skipped commits are left: the first bad one is one of these.
    pub maybe: Vec<Oid>,
    /// Subjects of the commits the banner names.
    subjects: Vec<(Oid, String)>,
}

impl State {
    pub fn subject(&self, oid: Oid) -> &str {
        self.subjects
            .iter()
            .find(|s| s.0 == oid)
            .map(|s| s.1.as_str())
            .unwrap_or("")
    }

    /// Testing: both ends known, not found yet.
    pub fn testing(&self) -> bool {
        self.active
            && self.bad.is_some()
            && !self.good.is_empty()
            && self.first_bad.is_none()
            && self.maybe.is_empty()
    }
}

/// Rough number of good / bad answers still needed for `left` candidates.
pub fn steps(left: usize) -> u32 {
    // ⌈log2(left + 1)⌉
    usize::BITS - left.leading_zeros()
}

/// Read the session (cheap when nothing is going on: one file check).
pub fn read(repo: &Repository) -> State {
    let dir = repo.path();
    if !dir.join("BISECT_START").exists() {
        return State::default();
    }
    let terms = std::fs::read_to_string(dir.join("BISECT_TERMS")).unwrap_or_default();
    let mut t = terms.lines().map(str::trim).filter(|l| !l.is_empty());
    let bad_term = t.next().unwrap_or("bad").to_string();
    let good_term = t.next().unwrap_or("good").to_string();
    let mut st = State {
        active: true,
        current: repo.head().ok().and_then(|h| h.target()),
        ..State::default()
    };
    if let Ok(refs) = repo.references_glob("refs/bisect/*") {
        for r in refs.flatten() {
            let (Ok(name), Some(target)) = (r.name(), r.target()) else {
                continue;
            };
            let name = name.trim_start_matches("refs/bisect/");
            if name == bad_term {
                st.bad = Some(target);
            } else if name.starts_with(&format!("{good_term}-")) {
                st.good.push(target);
            } else if name.starts_with("skip-") {
                st.skip.push(target);
            }
        }
    }
    st.bad_term = bad_term;
    st.good_term = good_term;
    if let (Some(bad), false) = (st.bad, st.good.is_empty()) {
        let candidates = candidates(repo, bad, &st.good);
        let unskipped: Vec<Oid> = candidates
            .iter()
            .copied()
            .filter(|o| *o != bad && !st.skip.contains(o))
            .collect();
        st.left = unskipped.len();
        if st.left == 0 {
            let skipped: Vec<Oid> = candidates
                .iter()
                .copied()
                .filter(|o| *o != bad && st.skip.contains(o))
                .collect();
            if skipped.is_empty() {
                st.first_bad = Some(bad);
            } else {
                st.maybe = skipped;
                st.maybe.push(bad);
            }
        }
    }
    let named: Vec<Oid> = st
        .current
        .iter()
        .chain(st.bad.iter())
        .chain(st.maybe.iter())
        .copied()
        .collect();
    st.subjects = named
        .into_iter()
        .filter_map(|o| {
            let c = repo.find_commit(o).ok()?;
            Some((o, c.summary().ok().flatten().unwrap_or("").to_string()))
        })
        .collect();
    st
}

/// Commits reachable from `bad` but from no good one (at most 100 000).
fn candidates(repo: &Repository, bad: Oid, good: &[Oid]) -> Vec<Oid> {
    let Ok(mut walk) = repo.revwalk() else {
        return Vec::new();
    };
    if walk.push(bad).is_err() {
        return Vec::new();
    }
    for g in good {
        let _ = walk.hide(*g);
    }
    walk.flatten().take(100_000).collect()
}

/// Per-tab cache + the banner's inputs.
#[derive(Default)]
pub struct Bisect {
    key: Option<(Option<std::time::SystemTime>, u64, bool, Option<Oid>)>,
    pub state: State,
    /// Run command… window open, and the command (kept for next time).
    run_open: bool,
    cmd: String,
    /// The ref typed for the missing end.
    other_end: String,
}

impl Bisect {
    /// Re-read when BISECT_LOG or HEAD changed.
    pub fn refresh(&mut self, repo: &Repository) {
        let dir = repo.path();
        let log = std::fs::metadata(dir.join("BISECT_LOG")).ok();
        let key = (
            log.as_ref().and_then(|m| m.modified().ok()),
            log.as_ref().map(|m| m.len()).unwrap_or(0),
            dir.join("BISECT_START").exists(),
            repo.head().ok().and_then(|h| h.target()),
        );
        if self.key != Some(key) {
            self.key = Some(key);
            self.state = read(repo);
        }
    }
}

/// What the commit menu (no tab access) needs.
#[derive(Clone)]
struct MenuCtx {
    active: bool,
    bad_term: String,
    good_term: String,
    blocked: Option<String>,
}

fn menu_id() -> egui::Id {
    egui::Id::unique("bisect_menu_ctx")
}

fn short(o: Oid) -> String {
    o.to_string()[..7].to_string()
}

/// The Bisect submenu of the commit menu (one call from `views::commit_context_menu`).
pub fn menu(ui: &mut egui::Ui, oid: &str, actions: &mut Vec<Action>) {
    let Some(m) = ui.ctx().data(|d| d.get_temp::<MenuCtx>(menu_id())) else {
        return;
    };
    let sha = oid.to_string();
    ui.menu_button("Bisect", |ui| {
        let mark =
            |ui: &mut egui::Ui, label: &str, hint: &str, op: Op, actions: &mut Vec<Action>| {
                let r = ui
                    .add_enabled(m.blocked.is_none(), egui::Button::new(label))
                    .on_hover_text(hint);
                let r = match &m.blocked {
                    Some(b) => r.on_disabled_hover_text(b),
                    None => r,
                };
                if r.clicked() {
                    actions.push(Action::Run(op));
                    ui.close();
                }
            };
        if m.active {
            mark(
                ui,
                &format!("Mark as {}", m.bad_term),
                "This commit has the bug",
                Op::BisectMark {
                    term: m.bad_term.clone(),
                    commit: Some(sha.clone()),
                },
                actions,
            );
            mark(
                ui,
                &format!("Mark as {}", m.good_term),
                "This commit doesn't have the bug",
                Op::BisectMark {
                    term: m.good_term.clone(),
                    commit: Some(sha.clone()),
                },
                actions,
            );
            mark(
                ui,
                "Skip",
                "Can't tell for this commit (doesn't build …)",
                Op::BisectMark {
                    term: "skip".into(),
                    commit: Some(sha.clone()),
                },
                actions,
            );
        } else {
            mark(
                ui,
                "Start: mark as bad",
                "Start finding the commit that broke something: this one has the bug",
                Op::BisectStart {
                    bad: Some(sha.clone()),
                    good: Vec::new(),
                },
                actions,
            );
            mark(
                ui,
                "Start: mark as good",
                "Start finding the commit that broke something: this one is fine",
                Op::BisectStart {
                    bad: None,
                    good: vec![sha.clone()],
                },
                actions,
            );
        }
    });
}

/// The banner above History / Changes while bisecting (also feeds the commit menu).
pub fn banner(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    tab.bisect.refresh(&tab.repo.repo);
    let st = tab.bisect.state.clone();
    let blocked = match tab.repo.repo.state() {
        git2::RepositoryState::Clean | git2::RepositoryState::Bisect => None,
        _ => crate::rewrite::blocked(&tab.repo.repo),
    };
    let ctx_info = MenuCtx {
        active: st.active,
        bad_term: if st.active {
            st.bad_term.clone()
        } else {
            "bad".into()
        },
        good_term: if st.active {
            st.good_term.clone()
        } else {
            "good".into()
        },
        blocked,
    };
    ui.ctx().data_mut(|d| d.insert_temp(menu_id(), ctx_info));
    if !st.active {
        return;
    }
    let p = pal(ui);
    let found = st.first_bad.is_some();
    let tint = if found || !st.maybe.is_empty() {
        p.red
    } else {
        p.blue
    };
    let mark = |term: &str, commit: Option<Oid>| {
        Action::Run(Op::BisectMark {
            term: term.to_string(),
            commit: commit.map(|o| o.to_string()),
        })
    };
    let (bad_t, good_t) = (st.bad_term.clone(), st.good_term.clone());
    egui::Frame::new()
        .fill(theme::alpha(tint, 0.12))
        .stroke(Stroke::new(1.0, theme::alpha(tint, 0.35)))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .corner_radius(8.0)
        .show(ui, |ui| {
            let text = if let Some(b) = st.first_bad {
                format!("🐞  First {bad_t} commit: {} {}", short(b), st.subject(b))
            } else if !st.maybe.is_empty() {
                format!(
                    "Only skipped commits are left — the first {bad_t} commit is one of: {}",
                    st.maybe
                        .iter()
                        .map(|o| short(*o))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else if st.testing() {
                let cur = st
                    .current
                    .map(|c| format!("{} {}", short(c), st.subject(c)));
                format!(
                    "Bisecting · about {} step{} left ({} commit{}) · testing {}",
                    steps(st.left),
                    if steps(st.left) == 1 { "" } else { "s" },
                    st.left,
                    if st.left == 1 { "" } else { "s" },
                    cur.unwrap_or_default()
                )
            } else if let Some(b) = st.bad {
                format!(
                    "Bisecting · {bad_t}: {} {} — now mark a {good_t} commit, one without the \
                     bug (right-click it → Bisect, or type a tag / SHA):",
                    short(b),
                    st.subject(b)
                )
            } else if !st.good.is_empty() {
                format!(
                    "Bisecting · {} {good_t} commit{} marked — now mark a {bad_t} one, with the \
                     bug (right-click it → Bisect, or type a tag / SHA):",
                    st.good.len(),
                    if st.good.len() == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "Bisect started — mark a {bad_t} commit and a {good_t} one: right-click them \
                     → Bisect."
                )
            };
            ui.add(egui::Label::new(RichText::new(text).color(tint)).wrap());
            ui.horizontal_wrapped(|ui| {
                if st.testing() {
                    let btn = |label: &str, fill| {
                        egui::Button::new(RichText::new(label).strong().color(p.on_accent))
                            .fill(fill)
                            .stroke(Stroke::NONE)
                    };
                    if ui
                        .add(btn(&format!("{} — no bug", capital(&good_t)), p.green))
                        .on_hover_text("The commit being tested works")
                        .clicked()
                    {
                        actions.push(mark(&good_t, None));
                    }
                    if ui
                        .add(btn(&format!("{} — has the bug", capital(&bad_t)), p.red))
                        .on_hover_text("The commit being tested is broken")
                        .clicked()
                    {
                        actions.push(mark(&bad_t, None));
                    }
                    if ui
                        .button("Skip")
                        .on_hover_text("Can't tell for this commit — try a nearby one")
                        .clicked()
                    {
                        actions.push(mark("skip", None));
                    }
                    if ui
                        .button("Run command…")
                        .on_hover_text("Let a test script answer for every step (git bisect run)")
                        .clicked()
                    {
                        tab.bisect.run_open = true;
                    }
                } else if let Some(b) = st.first_bad {
                    if ui.button("Show").clicked() {
                        tab.view = View::History;
                        tab.select_commit(b);
                        tab.scroll_to_selected = true;
                    }
                } else if st.maybe.is_empty() && (st.bad.is_none() || st.good.is_empty()) {
                    // the missing end: a ref typed in, or HEAD
                    let want = if st.bad.is_some() { &good_t } else { &bad_t };
                    ui.add(
                        egui::TextEdit::singleline(&mut tab.bisect.other_end)
                            .hint_text("tag, branch or SHA")
                            .desired_width(160.0),
                    );
                    let rev = tab.bisect.other_end.trim().to_string();
                    let found = (!rev.is_empty())
                        .then(|| tab.repo.repo.revparse_single(&rev).ok())
                        .flatten()
                        .and_then(|o| o.peel_to_commit().ok())
                        .map(|c| c.id());
                    let r = ui
                        .add_enabled(found.is_some(), egui::Button::new(format!("Mark {want}")))
                        .on_disabled_hover_text("Type a tag, branch or commit SHA");
                    if r.clicked() {
                        actions.push(mark(want, found));
                        tab.bisect.other_end.clear();
                    }
                    if let Some(h) = st
                        .current
                        .filter(|h| st.bad != Some(*h) && !st.good.contains(h))
                    {
                        if ui
                            .button(format!("Mark HEAD ({}) {want}", short(h)))
                            .clicked()
                        {
                            actions.push(mark(want, None));
                        }
                    }
                }
                if ui
                    .button("Reset")
                    .on_hover_text("End the bisect and go back to where you started")
                    .clicked()
                {
                    actions.push(Action::Run(Op::BisectReset));
                }
            });
        });
    ui.add_space(6.0);
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Good / bad / skipped / testing pill on a History row; returns the next x.
pub fn paint_mark(ui: &egui::Ui, b: &Bisect, oid: Oid, x: f32, cy: f32, max_x: f32) -> f32 {
    let st = &b.state;
    if !st.active {
        return x;
    }
    let p = pal(ui);
    let (text, color) = if st.first_bad == Some(oid) {
        (format!("first {}", st.bad_term), p.red)
    } else if st.bad == Some(oid) {
        (st.bad_term.clone(), p.red)
    } else if st.good.contains(&oid) {
        (st.good_term.clone(), p.green)
    } else if st.skip.contains(&oid) {
        ("skipped".to_string(), p.subtext)
    } else if st.current == Some(oid) && st.testing() {
        ("testing".to_string(), p.blue)
    } else {
        return x;
    };
    if x + 30.0 > max_x {
        return x;
    }
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(11.0), color);
    let w = (galley.size().x + 12.0).min(max_x - x - 4.0);
    let rect = Rect::from_min_size(pos2(x, cy - 9.0), vec2(w, 18.0));
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 9.0, theme::alpha(color, 0.22));
    painter.rect_stroke(
        rect,
        9.0,
        Stroke::new(1.0, theme::alpha(color, 0.7)),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        pos2(rect.left() + 6.0, cy - galley.size().y / 2.0),
        galley,
        color,
    );
    x + w + 5.0
}

/// The Run command… window of the active tab.
pub fn window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    if !tab.bisect.run_open {
        return;
    }
    let p = theme::palette(ctx.global_style().visuals.dark_mode);
    let b = &mut tab.bisect;
    let mut close = false;
    egui::Modal::new(egui::Id::unique("bisect_run")).show(ctx, |ui| {
        ui.set_width(520.0);
        ui.heading("Bisect: run a command");
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Runs at every step in the repository folder (sh -c): exit 0 = good, 1–127 = bad, \
                 125 = can't test (skip). Output goes to the Git console.",
            )
            .small()
            .color(p.subtext),
        );
        ui.add_space(8.0);
        let r = ui.add(
            egui::TextEdit::singleline(&mut b.cmd)
                .hint_text("e.g. cargo test parser  ·  npm test  ·  ./check.sh")
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !r.has_focus() && b.cmd.is_empty() {
            r.request_focus();
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ok = !b.cmd.trim().is_empty();
            if theme::primary_button(ui, "Run", ok).clicked() || (enter && ok) {
                actions.push(Action::Run(Op::BisectRun(b.cmd.trim().to_string())));
                close = true;
            }
            if ui
                .add(egui::Button::new("Cancel").min_size(vec2(0.0, 28.0)))
                .clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });
    });
    if close {
        b.run_open = false;
    }
}

/// Debug `FOXGIT_DEMO=bisectrun` opens the Run command… window (with a bisect going on).
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, key: &str, arg: &str) {
    if key == "bisectrun" {
        tab.bisect.run_open = true;
        tab.bisect.cmd = arg.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_the_steps() {
        assert_eq!(steps(0), 0);
        assert_eq!(steps(1), 1);
        assert_eq!(steps(2), 2);
        assert_eq!(steps(3), 2);
        assert_eq!(steps(7), 3);
        assert_eq!(steps(8), 4);
        assert_eq!(steps(1000), 10);
    }
}
