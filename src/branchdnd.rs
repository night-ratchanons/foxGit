//! Drag a branch onto another branch (sidebar rows and the branch labels in the graph) → a menu:
//! Merge src into dst (or "Checkout dst and merge src"), Rebase src onto dst, Create pull request
//! src → dst when the repository has a GitHub remote. The choices go through the same
//! confirmations as the branch menu's Merge / Rebase.
//!
//! Rows only record what was dropped where ([`row`], [`badge`]); [`overlay`] (once per frame)
//! paints the drag preview and the drop menu, and pushes the picked [`Action`].

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{Op, RefKind, RefLabel};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, FontId, Id, Rect, RichText, Sense, Stroke};

/// A branch being dragged / dropped on: `origin/x` when `remote`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dragged {
    pub name: String,
    pub remote: bool,
}

impl Dragged {
    pub fn local(name: &str) -> Self {
        Self {
            name: name.to_string(),
            remote: false,
        }
    }

    pub fn remote(name: &str) -> Self {
        Self {
            name: name.to_string(),
            remote: true,
        }
    }
}

/// A drop waiting for the user to pick from the menu.
#[derive(Clone, Debug)]
struct Pending {
    src: Dragged,
    dst: Dragged,
    pos: egui::Pos2,
    /// Pass it was dropped in (the release must not count as a click outside the menu).
    pass: u64,
}

fn pending_id(tab_id: u64) -> Id {
    Id::unique(("branch_drop", tab_id))
}

fn hover_id() -> Id {
    Id::unique("branch_drop_hover")
}

/// Can `src` be dropped on `dst` at all (something to offer)?
pub fn can_drop(src: &Dragged, dst: &Dragged) -> bool {
    src != dst && (!src.remote || !dst.remote)
}

// ---------------------------------------------------------------------------
// Git operations
// ---------------------------------------------------------------------------

/// Write operations a drop can need beyond the existing `Op::Merge` / `Op::Rebase` (which work
/// on the checked-out branch).
#[derive(Clone, Debug, PartialEq)]
pub enum DropOp {
    /// `git checkout <branch>` then `git merge --no-edit <merge>`.
    CheckoutMerge { branch: String, merge: String },
    /// `git rebase <onto> <branch>`: switches to `branch` and rebases it.
    RebaseBranch { branch: String, onto: String },
}

pub type Steps = Vec<(Vec<String>, Option<Vec<u8>>)>;

impl DropOp {
    pub fn title(&self) -> String {
        match self {
            DropOp::CheckoutMerge { branch, merge } => {
                format!("Checkout {branch} and merge {merge}")
            }
            DropOp::RebaseBranch { branch, onto } => format!("Rebase {branch} onto {onto}"),
        }
    }

    /// The git commands, run one after another (stopping at the first failure).
    pub fn steps(&self) -> Steps {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            DropOp::CheckoutMerge { branch, merge } => vec![
                (s(&["checkout", branch]), None),
                (s(&["merge", "--no-edit", merge]), None),
            ],
            DropOp::RebaseBranch { branch, onto } => {
                vec![(s(&["rebase", onto, branch]), None)]
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Choices
// ---------------------------------------------------------------------------

/// One entry of the drop menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Merge src into dst; `checkout` = dst isn't the current branch yet.
    Merge { checkout: bool },
    /// Rebase src onto dst; `checkout` = src isn't the current branch yet.
    Rebase { checkout: bool },
    /// New pull request (branch names on the GitHub remote).
    Pr { head: String, base: String },
}

/// What dropping `src` on `dst` can do. `head` = the checked-out branch, `github` = the name of
/// the GitHub remote.
pub fn choices(
    src: &Dragged,
    dst: &Dragged,
    head: Option<&str>,
    github: Option<&str>,
) -> Vec<Choice> {
    let mut v = Vec::new();
    if !can_drop(src, dst) {
        return v;
    }
    if !dst.remote {
        v.push(Choice::Merge {
            checkout: head != Some(dst.name.as_str()),
        });
    }
    if !src.remote {
        v.push(Choice::Rebase {
            checkout: head != Some(src.name.as_str()),
        });
    }
    if let Some(r) = github {
        let on_remote = |d: &Dragged| -> Option<String> {
            if d.remote {
                d.name.strip_prefix(&format!("{r}/")).map(String::from)
            } else {
                Some(d.name.clone())
            }
        };
        if let (Some(h), Some(b)) = (on_remote(src), on_remote(dst)) {
            if h != b {
                v.push(Choice::Pr { head: h, base: b });
            }
        }
    }
    v
}

/// The menu label of a choice.
pub fn label(c: &Choice, src: &str, dst: &str) -> String {
    match c {
        Choice::Merge { checkout: false } => format!("Merge {src} into {dst}"),
        Choice::Merge { checkout: true } => format!("Checkout {dst} and merge {src}"),
        Choice::Rebase { checkout: false } => format!("Rebase {src} onto {dst}"),
        Choice::Rebase { checkout: true } => format!("Checkout {src} and rebase onto {dst}"),
        Choice::Pr { head, base } => format!("Create pull request {head} → {base}"),
    }
}

/// The action a choice runs: the same confirmations as the branch menu's Merge / Rebase.
pub fn action(c: &Choice, src: &str, dst: &str, current: &str, dirty: bool) -> Action {
    let dirty_note = if dirty {
        "\n\n⚠ You have uncommitted changes: git carries them over when they don't clash, \
         otherwise the checkout stops."
    } else {
        ""
    };
    match c {
        Choice::Merge { checkout: false } => Action::Dialog(Dialog::Confirm {
            title: "Merge".into(),
            text: format!("Merge '{src}' into '{dst}'?"),
            op: Op::Merge(src.to_string()),
            danger: false,
        }),
        Choice::Merge { checkout: true } => Action::Dialog(Dialog::Confirm {
            title: "Checkout and merge".into(),
            text: format!(
                "Switch from '{current}' to '{dst}' and merge '{src}' into it?{dirty_note}"
            ),
            op: Op::BranchDrop(DropOp::CheckoutMerge {
                branch: dst.to_string(),
                merge: src.to_string(),
            }),
            danger: false,
        }),
        Choice::Rebase { checkout: false } => Action::Dialog(Dialog::Confirm {
            title: "Rebase".into(),
            text: format!("Rebase '{src}' onto '{dst}'?"),
            op: Op::Rebase(dst.to_string()),
            danger: true,
        }),
        Choice::Rebase { checkout: true } => Action::Dialog(Dialog::Confirm {
            title: "Checkout and rebase".into(),
            text: format!(
                "Switch from '{current}' to '{src}' and rebase it onto '{dst}'?\n\
                 Its commits are rewritten (new SHAs).{dirty_note}"
            ),
            op: Op::BranchDrop(DropOp::RebaseBranch {
                branch: src.to_string(),
                onto: dst.to_string(),
            }),
            danger: true,
        }),
        Choice::Pr { head, base } => Action::CreatePr {
            head: head.clone(),
            base: base.clone(),
        },
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

/// A sidebar branch row: drag it, or drop another branch on it. (The row must sense drags.)
pub fn row(ui: &egui::Ui, resp: &egui::Response, tab_id: u64, me: Dragged) {
    resp.dnd_set_drag_payload(me.clone());
    drop_zone(ui, resp.rect, resp, tab_id, me, 6.0);
}

/// A branch label in the graph: the same, over its painted rect.
pub fn badge(
    ui: &egui::Ui,
    rect: Rect,
    label: &RefLabel,
    tab_id: u64,
    salt: impl std::hash::Hash + std::fmt::Debug,
) {
    let me = match label.kind {
        RefKind::Head | RefKind::Local => Dragged::local(&label.name),
        RefKind::Remote => Dragged::remote(&label.name),
        RefKind::Tag => return,
    };
    if rect.width() < 8.0 {
        return;
    }
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("ref_badge_dnd", salt)),
        Sense::drag(),
    );
    resp.dnd_set_drag_payload(me.clone());
    drop_zone(ui, rect, &resp, tab_id, me, 5.0);
}

fn drop_zone(
    ui: &egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    tab_id: u64,
    me: Dragged,
    round: f32,
) {
    let ctx = ui.ctx();
    if let Some(src) = resp.dnd_hover_payload::<Dragged>() {
        if can_drop(&src, &me) {
            let p = pal(ui);
            ui.painter()
                .rect_filled(rect, round, theme::alpha(p.accent, 0.16));
            ui.painter().rect_stroke(
                rect.shrink(0.5),
                round,
                Stroke::new(1.5, p.accent),
                egui::StrokeKind::Inside,
            );
            let pass = ctx.cumulative_pass_nr();
            ctx.data_mut(|d| d.insert_temp(hover_id(), (me.clone(), pass)));
        }
    }
    if let Some(src) = resp.dnd_release_payload::<Dragged>() {
        if can_drop(&src, &me) {
            let pos = ctx.pointer_latest_pos().unwrap_or(rect.center());
            let pending = Pending {
                src: (*src).clone(),
                dst: me,
                pos,
                pass: ctx.cumulative_pass_nr(),
            };
            ctx.data_mut(|d| d.insert_temp(pending_id(tab_id), pending));
            ctx.request_repaint();
        }
    }
}

/// The GitHub remote of the tab (the one New pull request uses), if any.
fn github_remote(tab: &RepoTab) -> Option<String> {
    let is_gh = |r: &String| {
        tab.refs
            .remote_urls
            .get(r)
            .and_then(|u| crate::github::repo_slug(u))
            .is_some()
    };
    let names = &tab.refs.remote_names;
    names
        .iter()
        .find(|r| *r == "origin" && is_gh(r))
        .or_else(|| names.iter().find(|r| is_gh(r)))
        .cloned()
}

/// Drag preview next to the pointer, and the menu of a drop. Call once per frame.
pub fn overlay(ui: &egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    let p = pal(ui);
    let pass = ctx.cumulative_pass_nr();
    if let Some(src) = egui::DragAndDrop::payload::<Dragged>(&ctx) {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let at = ctx.pointer_latest_pos();
        #[cfg(debug_assertions)]
        let at = at.or_else(|| ctx.data(|d| d.get_temp::<egui::Pos2>(demo_pos_id())));
        if let Some(at) = at {
            let over = ctx
                .data(|d| d.get_temp::<(Dragged, u64)>(hover_id()))
                .filter(|(_, n)| n + 1 >= pass)
                .map(|(d, _)| d);
            let text = match &over {
                Some(dst) => format!("{}  {}  →  {}", theme::BRANCH, src.name, dst.name),
                None => format!("{}  {}", theme::BRANCH, src.name),
            };
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                Id::unique("branch_drag_preview"),
            ));
            let g = painter.layout_no_wrap(text, FontId::proportional(12.5), p.on_accent);
            let rect = Rect::from_min_size(at + vec2(14.0, 8.0), g.size() + vec2(18.0, 10.0));
            painter.rect_filled(
                rect.translate(vec2(0.0, 2.0)),
                7.0,
                theme::alpha(p.crust, 0.5),
            );
            painter.rect_filled(
                rect,
                7.0,
                if over.is_some() { p.accent } else { p.surface2 },
            );
            painter.galley(rect.min + vec2(9.0, 5.0), g, p.on_accent);
            if over.is_none() {
                let hint = painter.layout_no_wrap(
                    "Drop on a branch to merge, rebase or open a pull request".into(),
                    FontId::proportional(11.0),
                    p.subtext,
                );
                painter.galley(
                    pos2(rect.left() + 2.0, rect.bottom() + 4.0),
                    hint,
                    p.subtext,
                );
            }
        }
        ctx.request_repaint();
    }

    let id = pending_id(tab.id);
    let Some(drop) = ctx.data(|d| d.get_temp::<Pending>(id)) else {
        return;
    };
    let head = tab
        .refs
        .head_name
        .clone()
        .filter(|_| !tab.refs.head_detached);
    let list = choices(
        &drop.src,
        &drop.dst,
        head.as_deref(),
        github_remote(tab).as_deref(),
    );
    let current = head.clone().unwrap_or_else(|| "detached HEAD".into());
    let dirty = !tab.status.is_clean();
    let mut close = list.is_empty();
    let area = egui::Area::new(id.with("menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(drop.pos + vec2(4.0, 4.0))
        .constrain(true)
        .show(&ctx, |ui| {
            egui::containers::menu::menu_style(ui.style_mut());
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.set_min_width(260.0);
                    ui.label(
                        RichText::new(format!(
                            "{}  {}  →  {}",
                            theme::BRANCH,
                            drop.src.name,
                            drop.dst.name
                        ))
                        .small()
                        .color(p.faint),
                    );
                    ui.add_space(2.0);
                    for c in &list {
                        let tip = match c {
                            Choice::Merge { checkout: true } => {
                                format!("Switches to {} first", drop.dst.name)
                            }
                            Choice::Rebase { checkout: true } => {
                                format!("Switches to {} first", drop.src.name)
                            }
                            Choice::Pr { .. } => "Opens the New pull request form".to_string(),
                            _ => String::new(),
                        };
                        let b = ui.button(label(c, &drop.src.name, &drop.dst.name));
                        let b = if tip.is_empty() {
                            b
                        } else {
                            b.on_hover_text(tip)
                        };
                        if b.clicked() {
                            actions.push(action(
                                c,
                                &drop.src.name,
                                &drop.dst.name,
                                &current,
                                dirty,
                            ));
                            close = true;
                        }
                    }
                    ui.separator();
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        });
    let fresh = pass <= drop.pass + 1;
    if (!fresh && area.response.clicked_elsewhere())
        || ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        close = true;
    }
    if close {
        ctx.data_mut(|d| d.remove::<Pending>(id));
    }
}

#[cfg(debug_assertions)]
fn demo_pos_id() -> Id {
    Id::unique("branch_drag_demo_pos")
}

/// Dev only (`FOXGIT_DEMO=dropmenu[:<src>|drag]`): the menu of dropping `src` (default: the first
/// other local branch) on the current branch.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, tab: &RepoTab, arg: &str) {
    if arg == "drag" {
        // the drag preview over the current branch's row (no mouse in a screenshot run)
        let (Some(src), Some(dst)) = (
            tab.refs.locals.iter().find(|b| !b.is_head),
            tab.refs.head_name.clone(),
        ) else {
            return;
        };
        egui::DragAndDrop::set_payload(ctx, Dragged::local(&src.name));
        ctx.data_mut(|d| {
            d.insert_temp(demo_pos_id(), pos2(250.0, 240.0));
            d.insert_temp(hover_id(), (Dragged::local(&dst), u64::MAX / 2));
        });
        return;
    }
    let src = if arg.is_empty() {
        tab.refs
            .locals
            .iter()
            .find(|b| !b.is_head)
            .map(|b| b.name.clone())
    } else {
        Some(arg.to_string())
    };
    let (Some(src), Some(dst)) = (src, tab.refs.head_name.clone()) else {
        return;
    };
    let pending = Pending {
        src: Dragged::local(&src),
        dst: Dragged::local(&dst),
        pos: pos2(330.0, 330.0),
        pass: u64::MAX - 1,
    };
    ctx.data_mut(|d| d.insert_temp(pending_id(tab.id), pending));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{run_git, Repo};
    use std::fs;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
    }

    fn head_name(d: &Path) -> String {
        let r = Repo::open(d).unwrap();
        let h = r.repo.head().unwrap();
        h.shorthand().unwrap().to_string()
    }

    fn tip(d: &Path, rev: &str) -> git2::Oid {
        let r = Repo::open(d).unwrap();
        let id = r.repo.revparse_single(rev).unwrap().id();
        id
    }

    /// main: a → b ; feature: a → f ; HEAD on `work` (from a)
    fn setup() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "a\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "a"]);
        git(d, &["branch", "work"]);
        git(d, &["checkout", "-q", "-b", "feature"]);
        fs::write(d.join("f.txt"), "f\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "f"]);
        git(d, &["checkout", "-q", "main"]);
        fs::write(d.join("b.txt"), "b\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "b"]);
        git(d, &["checkout", "-q", "work"]);
        t
    }

    #[test]
    fn checkout_and_merge_into_another_branch() {
        let t = setup();
        let d = t.path();
        let op = Op::BranchDrop(DropOp::CheckoutMerge {
            branch: "main".into(),
            merge: "feature".into(),
        });
        assert_eq!(op.title(), "Checkout main and merge feature");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        assert!(out.text.contains("$ git checkout main"));
        assert_eq!(head_name(d), "main");
        assert!(d.join("f.txt").exists() && d.join("b.txt").exists());
        let r = Repo::open(d).unwrap();
        let c = r.repo.find_commit(tip(d, "main")).unwrap();
        assert_eq!(c.parent_count(), 2, "a merge commit");
    }

    #[test]
    fn rebase_a_branch_that_is_not_checked_out() {
        let t = setup();
        let d = t.path();
        let op = Op::BranchDrop(DropOp::RebaseBranch {
            branch: "feature".into(),
            onto: "main".into(),
        });
        assert_eq!(op.title(), "Rebase feature onto main");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        assert_eq!(head_name(d), "feature");
        let r = Repo::open(d).unwrap();
        let f = r.repo.find_commit(tip(d, "feature")).unwrap();
        assert_eq!(
            f.parent_id(0).unwrap(),
            tip(d, "main"),
            "feature now sits on main"
        );
    }

    #[test]
    fn a_conflicting_merge_stops_for_the_conflict_view() {
        let t = setup();
        let d = t.path();
        git(d, &["checkout", "-q", "feature"]);
        fs::write(d.join("b.txt"), "other\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "clash"]);
        git(d, &["checkout", "-q", "work"]);
        let out = Op::BranchDrop(DropOp::CheckoutMerge {
            branch: "main".into(),
            merge: "feature".into(),
        })
        .run(d);
        assert!(!out.ok);
        let r = Repo::open(d).unwrap();
        assert_eq!(r.repo.state(), git2::RepositoryState::Merge);
    }

    /// Drive egui with a real pointer drag from one row onto another.
    #[test]
    fn dragging_a_row_onto_another_records_the_drop() {
        use egui::{Event, PointerButton};
        let ctx = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                for name in ["main", "feature"] {
                    let (_, resp) =
                        ui.allocate_exact_size(vec2(200.0, 24.0), Sense::click_and_drag());
                    row(ui, &resp, 7, Dragged::local(name));
                }
            });
            out.drop_without_applying_deltas();
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let (main, feature) = (pos2(50.0, 12.0), pos2(50.0, 40.0));
        frame(vec![Event::PointerMoved(feature)]);
        frame(vec![button(feature, true)]);
        for i in 1..=6 {
            frame(vec![Event::PointerMoved(
                feature.lerp(main, i as f32 / 6.0),
            )]);
        }
        assert!(egui::DragAndDrop::has_payload_of_type::<Dragged>(&ctx));
        // hovering main while dragging marks it as the target
        let over = ctx.data(|d| d.get_temp::<(Dragged, u64)>(hover_id()));
        assert_eq!(over.map(|o| o.0), Some(Dragged::local("main")));
        frame(vec![button(main, false)]);
        let p = ctx
            .data(|d| d.get_temp::<Pending>(pending_id(7)))
            .expect("the drop was recorded");
        assert_eq!(p.src, Dragged::local("feature"));
        assert_eq!(p.dst, Dragged::local("main"));
        assert!(!egui::DragAndDrop::has_any_payload(&ctx));
    }

    #[test]
    fn drop_choices() {
        let l = Dragged::local;
        let r = Dragged::remote;
        // feature onto the checked-out main
        assert_eq!(
            choices(&l("feature"), &l("main"), Some("main"), Some("origin")),
            vec![
                Choice::Merge { checkout: false },
                Choice::Rebase { checkout: true },
                Choice::Pr {
                    head: "feature".into(),
                    base: "main".into()
                },
            ]
        );
        // the checked-out feature onto main, no GitHub remote
        assert_eq!(
            choices(&l("feature"), &l("main"), Some("feature"), None),
            vec![
                Choice::Merge { checkout: true },
                Choice::Rebase { checkout: false }
            ]
        );
        // a remote branch onto a local one: merge it in; no rebase of a remote branch
        assert_eq!(
            choices(&r("origin/x"), &l("main"), Some("main"), Some("origin")),
            vec![
                Choice::Merge { checkout: false },
                Choice::Pr {
                    head: "x".into(),
                    base: "main".into()
                }
            ]
        );
        // onto a remote branch: rebase onto it, PR into it; never merge into a remote branch
        assert_eq!(
            choices(&l("x"), &r("origin/main"), Some("x"), Some("origin")),
            vec![
                Choice::Rebase { checkout: false },
                Choice::Pr {
                    head: "x".into(),
                    base: "main".into()
                }
            ]
        );
        // a branch of another remote can't be a PR head; its own tracking branch isn't a PR
        assert!(!choices(&r("fork/x"), &l("main"), None, Some("origin"))
            .iter()
            .any(|c| matches!(c, Choice::Pr { .. })));
        assert!(!choices(&l("x"), &r("origin/x"), None, Some("origin"))
            .iter()
            .any(|c| matches!(c, Choice::Pr { .. })));
        assert!(choices(&l("a"), &l("a"), None, None).is_empty());
        assert!(choices(&r("origin/a"), &r("origin/b"), None, None).is_empty());
        assert_eq!(
            label(&Choice::Merge { checkout: true }, "feature", "main"),
            "Checkout main and merge feature"
        );
    }

    #[test]
    fn choices_use_the_existing_merge_and_rebase_ops() {
        let a = action(
            &Choice::Merge { checkout: false },
            "f",
            "main",
            "main",
            false,
        );
        assert!(matches!(
            a,
            Action::Dialog(Dialog::Confirm { op: Op::Merge(ref b), danger: false, .. }) if b == "f"
        ));
        let a = action(&Choice::Rebase { checkout: false }, "f", "main", "f", false);
        assert!(matches!(
            a,
            Action::Dialog(Dialog::Confirm { op: Op::Rebase(ref b), danger: true, .. }) if b == "main"
        ));
        let a = action(&Choice::Merge { checkout: true }, "f", "main", "work", true);
        match a {
            Action::Dialog(Dialog::Confirm { text, op, .. }) => {
                assert!(text.contains("uncommitted"));
                assert_eq!(
                    op,
                    Op::BranchDrop(DropOp::CheckoutMerge {
                        branch: "main".into(),
                        merge: "f".into()
                    })
                );
            }
            _ => panic!("expected a confirmation"),
        }
    }
}
