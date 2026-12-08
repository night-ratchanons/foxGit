//! Quick history edits (History → right-click a commit of the current branch): Edit message…,
//! Squash / Fixup into parent, Drop commit…, Move up / down, Squash selected…, and dragging a
//! commit row to another place in the list. Each edit is a plan for the interactive rebase —
//! `rebase::Row`s → `rebase::todo` → `Op::RebaseInteractive` — so there is one rebase engine;
//! only HEAD's own message goes through `Op::AmendMessage` (`commit --amend --only`).
//!
//! Editable = HEAD's first-parent line after its last merge (`Line`): rebasing across a merge
//! would flatten it. Squash keeps both messages by setting the combined text explicitly (an
//! `exec … --amend -F` in the todo), so lines starting with `#` survive.

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{Op, Sequence};
use crate::rebase::{self, Act, Row};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, FontId, Rect, RichText, Stroke};
use git2::{Oid, Repository};
use std::sync::Arc;

/// How far back quick edits reach (older commits: Interactive rebase…).
pub const MAX_LINE: usize = 300;

/// The editable part of HEAD's history.
#[derive(Clone, Debug, Default)]
pub struct Line {
    /// Newest (HEAD) first; never a merge.
    pub rows: Vec<Row>,
    /// Parent of the oldest row: the merge commit the line stopped at, or the commit past the
    /// limit. `None` = the oldest row is the root commit (`git rebase --root`).
    pub below: Option<Oid>,
    /// The line stopped at this merge commit.
    pub merge: Option<Oid>,
    /// Rows from this index on are on a remote-tracking branch already.
    pub pushed_from: Option<usize>,
}

impl Line {
    pub fn pos(&self, oid: Oid) -> Option<usize> {
        self.rows.iter().position(|r| r.oid == oid)
    }

    pub fn is_pushed(&self, oid: Oid) -> bool {
        match (self.pos(oid), self.pushed_from) {
            (Some(i), Some(p)) => i >= p,
            _ => false,
        }
    }

    /// Why `oid` (not in the line) can't be edited.
    pub fn not_editable(&self, oid: Oid) -> String {
        if self.merge == Some(oid) {
            "Merge commits can't be edited here".into()
        } else if self.rows.is_empty() {
            "HEAD is a merge commit — there's nothing after it to edit".into()
        } else {
            format!(
                "Only the current branch's commits after its last merge (up to {MAX_LINE}) can be \
                 edited here"
            )
        }
    }
}

/// HEAD's first-parent commits down to the last merge, the root, or `max`.
pub fn line(repo: &Repository, max: usize) -> Result<Line, String> {
    let e = |e: git2::Error| e.message().to_string();
    let mut c = repo.head().and_then(|h| h.peel_to_commit()).map_err(e)?;
    let mut line = Line::default();
    loop {
        if c.parent_count() > 1 {
            line.merge = Some(c.id());
            line.below = Some(c.id());
            break;
        }
        line.rows.push(Row {
            oid: c.id(),
            act: Act::Pick,
            message: c.message().ok().unwrap_or("").trim_end().to_string(),
            new_message: None,
            author: c.author().name().unwrap_or("").to_string(),
        });
        if c.parent_count() == 0 {
            break;
        }
        if line.rows.len() >= max {
            line.below = Some(c.parent_id(0).map_err(e)?);
            break;
        }
        c = c.parent(0).map_err(e)?;
    }
    let rows = &line.rows;
    line.pushed_from = first_true(rows.len(), |i| crate::undo::on_remote(repo, rows[i].oid));
    Ok(line)
}

/// The first index where `f` holds, for an `f` that stays true once it is (along a line, a
/// commit a remote has means its parents are there too).
pub fn first_true(n: usize, f: impl Fn(usize) -> bool) -> Option<usize> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if f(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    (lo < n).then_some(lo)
}

/// Why history can't be rewritten right now.
pub fn blocked(repo: &Repository) -> Option<String> {
    use git2::RepositoryState as S;
    match repo.state() {
        S::Clean => None,
        S::Bisect => Some("Bisecting — reset the bisect first".into()),
        s => Some(format!(
            "A {} is in progress — finish or abort it first",
            Sequence::of(s).map(|q| q.noun()).unwrap_or("git operation")
        )),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Reword(Oid, String),
    /// Melt into the parent, keeping both messages.
    Squash(Oid),
    /// Melt into the parent, keeping the parent's message.
    Fixup(Oid),
    Drop(Oid),
    /// Swap with the newer commit.
    MoveUp(Oid),
    /// Swap with the older commit.
    MoveDown(Oid),
    /// Put a commit at this newest-first index (drag & drop).
    Move(Oid, usize),
    /// Melt adjacent commits into their oldest one, with this message.
    SquashMany(Vec<Oid>, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub op: Op,
    /// The original commits that get new ids (or leave the branch).
    pub rewritten: Vec<Oid>,
    /// What happens, in words.
    pub summary: String,
}

fn subject(r: &Row) -> String {
    let s = r.message.lines().next().unwrap_or("").trim();
    let short: String = s.chars().take(50).collect();
    if short.len() < s.len() {
        format!("“{short}…”")
    } else {
        format!("“{short}”")
    }
}

/// The rebase (or amend / reset) that makes `edit` on `line`.
pub fn plan(line: &Line, edit: &Edit) -> Result<Plan, String> {
    let rows = &line.rows;
    let find = |oid: Oid| line.pos(oid).ok_or_else(|| line.not_editable(oid));
    let below_msg = |i: usize| -> String {
        if i + 1 < rows.len() {
            String::new()
        } else if line.merge.is_some() {
            "The commit below it is a merge commit".into()
        } else if line.below.is_some() {
            format!("The commit below it is more than {MAX_LINE} commits back")
        } else {
            "It's the first commit — there's nothing below it".into()
        }
    };
    let empty = |m: &str| {
        if m.trim().is_empty() {
            Err("The message is empty".to_string())
        } else {
            Ok(())
        }
    };
    // `d` = index of the oldest commit the rebase has to replay
    let (d, new, summary): (usize, Vec<Row>, String) = match edit {
        Edit::Reword(oid, msg) => {
            let i = find(*oid)?;
            empty(msg)?;
            if msg.trim() == rows[i].message.trim() {
                return Err("The message didn't change".into());
            }
            if i == 0 {
                return Ok(Plan {
                    op: Op::AmendMessage(msg.trim_end().to_string()),
                    rewritten: vec![*oid],
                    summary: format!("Edit the message of {}", subject(&rows[0])),
                });
            }
            let mut new = rows[..=i].to_vec();
            new[i].new_message = Some(msg.trim_end().to_string());
            (i, new, format!("Edit the message of {}", subject(&rows[i])))
        }
        Edit::Squash(oid) | Edit::Fixup(oid) => {
            let i = find(*oid)?;
            if i + 1 >= rows.len() {
                return Err(below_msg(i));
            }
            let mut new = rows[..=i + 1].to_vec();
            new[i].act = Act::Fixup;
            let squash = matches!(edit, Edit::Squash(_));
            if squash {
                new[i + 1].new_message = Some(format!(
                    "{}\n\n{}",
                    rows[i + 1].message.trim_end(),
                    rows[i].message.trim_end()
                ));
            }
            let verb = if squash { "Squash" } else { "Fixup" };
            let s = format!(
                "{verb} {} into {}",
                subject(&rows[i]),
                subject(&rows[i + 1])
            );
            (i + 1, new, s)
        }
        Edit::Drop(oid) => {
            let i = find(*oid)?;
            let s = format!("Drop {} — its changes leave the branch", subject(&rows[i]));
            if i == 0 && rows.len() == 1 {
                // nothing to keep in a rebase: move the branch back instead
                return match line.below {
                    Some(parent) => Ok(Plan {
                        op: Op::ResetTo {
                            commit: parent.to_string(),
                            mode: "keep".into(),
                        },
                        rewritten: vec![*oid],
                        summary: s,
                    }),
                    None => Err("It's the only commit — nothing would be left".into()),
                };
            }
            // dropping HEAD: replay its parent too (unchanged, so git keeps it as it is)
            let d = if i == 0 { 1 } else { i };
            let mut new = rows[..=d].to_vec();
            new[i].act = Act::Drop;
            (d, new, s)
        }
        Edit::MoveUp(oid) => {
            let i = find(*oid)?;
            if i == 0 {
                return Err("It's already the newest commit".into());
            }
            return plan(line, &Edit::Move(*oid, i - 1));
        }
        Edit::MoveDown(oid) => {
            let i = find(*oid)?;
            if i + 1 >= rows.len() {
                return Err(below_msg(i));
            }
            return plan(line, &Edit::Move(*oid, i + 1));
        }
        Edit::Move(oid, to) => {
            let i = find(*oid)?;
            let to = *to;
            if to >= rows.len() {
                return Err("It can't go below the last editable commit".into());
            }
            if to == i {
                return Err("Nothing to change".into());
            }
            let d = i.max(to);
            let mut new = rows[..=d].to_vec();
            let r = new.remove(i);
            new.insert(to, r);
            let s = if to < i {
                format!("Move {} above {}", subject(&rows[i]), subject(&new[to + 1]))
            } else {
                format!("Move {} below {}", subject(&rows[i]), subject(&new[to - 1]))
            };
            (d, new, s)
        }
        Edit::SquashMany(oids, msg) => {
            empty(msg)?;
            let mut idx = oids
                .iter()
                .map(|o| find(*o))
                .collect::<Result<Vec<_>, _>>()?;
            idx.sort_unstable();
            idx.dedup();
            if idx.len() < 2 {
                return Err("Pick at least two commits".into());
            }
            let (lo, hi) = (idx[0], idx[idx.len() - 1]);
            if hi - lo + 1 != idx.len() {
                return Err("The picked commits aren't next to each other".into());
            }
            let mut new = rows[..=hi].to_vec();
            for r in &mut new[lo..hi] {
                r.act = Act::Fixup;
            }
            new[hi].new_message = Some(msg.trim_end().to_string());
            (hi, new, format!("Squash {} commits into one", idx.len()))
        }
    };
    let base = if d + 1 < rows.len() {
        rows[d + 1].oid.to_string()
    } else {
        match line.below {
            Some(b) => b.to_string(),
            None => "--root".to_string(),
        }
    };
    // oldest first for the todo
    let old: Vec<&Row> = rows[..=d].iter().rev().collect();
    let new: Vec<Row> = new.into_iter().rev().collect();
    let (todo, messages) = rebase::todo(&new)?;
    let changed = |r: &Row, o: &Row| {
        r.oid != o.oid
            || r.act != Act::Pick
            || r.new_message
                .as_deref()
                .is_some_and(|m| m.trim() != r.message.trim())
    };
    let first = new
        .iter()
        .zip(&old)
        .position(|(r, o)| changed(r, o))
        .unwrap_or(0);
    Ok(Plan {
        op: Op::RebaseInteractive {
            base,
            todo,
            messages,
        },
        rewritten: old[first..].iter().map(|r| r.oid).collect(),
        summary,
    })
}

fn rewrites_text(n: usize) -> String {
    format!(
        "Rewrites {n} commit{} (uncommitted changes are stashed and put back). {} undoes it.",
        if n == 1 { "" } else { "s" },
        theme::shortcut("Z")
    )
}

const PUSHED: &str = "Some of these commits are already on the remote. Afterwards, pushing needs \
                      --force (with lease), and anyone who has them must rebase too.";

/// Run the plan, or ask first: always when commits a remote has are rewritten, else when
/// `confirm` (a title) is given.
fn action_for(line: &Line, p: Plan, confirm: Option<(&str, bool)>) -> Action {
    let pushed = p.rewritten.iter().any(|o| line.is_pushed(*o));
    if pushed {
        Action::Dialog(Dialog::Confirm {
            title: "Rewrite pushed commits?".into(),
            text: format!("{}.\n\n⚠ {PUSHED}", p.summary),
            op: p.op,
            danger: true,
        })
    } else if let Some((title, danger)) = confirm {
        Action::Dialog(Dialog::Confirm {
            title: title.into(),
            text: format!("{}?\n\n{}", p.summary, rewrites_text(p.rewritten.len())),
            op: p.op,
            danger,
        })
    } else {
        Action::Run(p.op)
    }
}

// ---------------------------------------------------------------------------
// Per-tab state, the commit menu, the message editor, drag & drop
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct TabState {
    /// The line, computed once per HEAD + remote tips.
    cache: Option<(u64, Arc<Line>)>,
    drag: Option<Drag>,
    editor: Option<Editor>,
    /// Debug builds (`FOXGIT_DEMO=rewritemenu:<rev>`): the menu items shown open.
    demo_menu: Option<Oid>,
}

struct Drag {
    oid: Oid,
    /// Gap (newest-first: 0 = above HEAD) under the pointer, and where to paint the marker.
    target: Option<(usize, f32, Rect)>,
    scrolled: bool,
}

struct Editor {
    kind: EditorKind,
    /// Commits shown above the text (short sha, subject), oldest first.
    list: Vec<(String, String)>,
    message: String,
    focus: bool,
    error: Option<String>,
}

#[derive(Clone)]
enum EditorKind {
    Reword(Oid),
    SquashMany(Vec<Oid>),
}

/// What the commit menu (no tab access) needs, put in egui's temp data by `prepare`.
#[derive(Clone)]
struct MenuCtx {
    line: Arc<Line>,
    blocked: Option<String>,
    sel: Vec<Oid>,
}

fn menu_id() -> egui::Id {
    egui::Id::unique("rewrite_menu_ctx")
}

fn request_id() -> egui::Id {
    egui::Id::unique("rewrite_request")
}

impl TabState {
    fn line(&self) -> Option<Arc<Line>> {
        self.cache.as_ref().map(|c| c.1.clone())
    }
}

/// Once per frame before the History list: refresh the line when HEAD or a remote moved.
pub fn prepare(ctx: &egui::Context, tab: &mut RepoTab) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tab.refs.head_oid.hash(&mut h);
    for r in &tab.refs.remotes {
        r.target.hash(&mut h);
    }
    let key = h.finish();
    if tab.rewrite.cache.as_ref().is_none_or(|c| c.0 != key) {
        let l = line(&tab.repo.repo, MAX_LINE).unwrap_or_default();
        // HEAD moved (an edit ran, a checkout …): picked commits may be gone
        let head = l.rows.first().map(|r| r.oid).or(l.merge);
        let old = tab.rewrite.line();
        if old.is_some_and(|o| o.rows.first().map(|r| r.oid).or(o.merge) != head) {
            tab.commit_sel.clear();
        }
        tab.rewrite.cache = Some((key, Arc::new(l)));
    }
    let m = MenuCtx {
        line: tab.rewrite.line().unwrap_or_default(),
        blocked: blocked(&tab.repo.repo),
        sel: tab.commit_sel.clone(),
    };
    ctx.data_mut(|d| d.insert_temp(menu_id(), m));
}

/// ⌘/Ctrl-click toggles a commit in `tab.commit_sel`, Shift-click picks the range from the
/// last clicked one (in list order). Generic: any feature working on several commits reads
/// `commit_sel`; a plain click clears it.
pub fn commit_click(tab: &mut RepoTab, oid: Oid, mods: egui::Modifiers) {
    let visible = |t: &RepoTab, o: Oid| match &t.filtered {
        Some(f) => f.iter().position(|&i| t.commits[i].oid == o),
        None => t.commits.iter().position(|c| c.oid == o),
    };
    let at = |t: &RepoTab, v: usize| match &t.filtered {
        Some(f) => t.commits[f[v]].oid,
        None => t.commits[v].oid,
    };
    if mods.shift {
        let anchor = tab.commit_anchor.or(tab.selected_commit);
        if let (Some(a), Some(b)) = (anchor.and_then(|a| visible(tab, a)), visible(tab, oid)) {
            let (lo, hi) = (a.min(b), a.max(b));
            tab.commit_sel = (lo..=hi).map(|v| at(tab, v)).collect();
            return;
        }
    }
    if tab.commit_sel.is_empty() {
        if let Some(s) = tab.selected_commit.filter(|s| *s != oid) {
            tab.commit_sel.push(s);
        }
    }
    match tab.commit_sel.iter().position(|o| *o == oid) {
        Some(i) => {
            tab.commit_sel.remove(i);
        }
        None => tab.commit_sel.push(oid),
    }
    tab.commit_anchor = Some(oid);
}

fn item(ui: &mut egui::Ui, label: &str, hint: &str, why_not: Option<&str>) -> bool {
    let r = ui
        .add_enabled(why_not.is_none(), egui::Button::new(label))
        .on_hover_text(hint);
    let r = match why_not {
        Some(w) => r.on_disabled_hover_text(w),
        None => r,
    };
    if r.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

/// The history-edit items of the commit menu (one call from `views::commit_context_menu`).
pub fn menu(ui: &mut egui::Ui, oid: &str, actions: &mut Vec<Action>) {
    let Some(m) = ui.ctx().data(|d| d.get_temp::<MenuCtx>(menu_id())) else {
        return;
    };
    let Ok(oid) = Oid::from_str(oid) else {
        return;
    };
    let line = &m.line;
    let pos = line.pos(oid);
    let why_not = m
        .blocked
        .clone()
        .or_else(|| pos.is_none().then(|| line.not_editable(oid)));
    let n = line.rows.len();
    let i = pos.unwrap_or(0);
    let below = why_not
        .clone()
        .or_else(|| plan(line, &Edit::Fixup(oid)).err());
    ui.separator();
    if item(
        ui,
        "Edit message…",
        "Reword this commit",
        why_not.as_deref(),
    ) {
        ui.ctx()
            .data_mut(|d| d.insert_temp(request_id(), EditorKind::Reword(oid)));
    }
    if item(
        ui,
        "Squash into parent",
        "Melt into the commit below, keeping both messages",
        below.as_deref(),
    ) {
        submit(line, Edit::Squash(oid), None, actions);
    }
    if item(
        ui,
        "Fixup into parent",
        "Melt into the commit below, keeping only its message",
        below.as_deref(),
    ) {
        submit(line, Edit::Fixup(oid), None, actions);
    }
    let up = why_not
        .clone()
        .or_else(|| (i == 0).then(|| "It's already the newest commit".to_string()));
    if item(ui, "Move up", "Swap with the newer commit", up.as_deref()) {
        submit(line, Edit::MoveUp(oid), None, actions);
    }
    let down = why_not.clone().or_else(|| {
        (i + 1 >= n).then(|| match plan(line, &Edit::MoveDown(oid)) {
            Err(e) => e,
            Ok(_) => String::new(),
        })
    });
    if item(
        ui,
        "Move down",
        "Swap with the older commit",
        down.as_deref(),
    ) {
        submit(line, Edit::MoveDown(oid), None, actions);
    }
    let drop = why_not
        .clone()
        .or_else(|| (n == 1 && line.below.is_none()).then(|| "It's the only commit".to_string()));
    if item(
        ui,
        "Drop commit…",
        "Remove the commit and its changes from the branch",
        drop.as_deref(),
    ) {
        submit(line, Edit::Drop(oid), Some(("Drop commit", true)), actions);
    }
    if m.sel.len() >= 2 && m.sel.contains(&oid) {
        let why = m
            .blocked
            .clone()
            .or_else(|| plan(line, &Edit::SquashMany(m.sel.clone(), "x".into())).err());
        if item(
            ui,
            &format!("Squash {} selected…", m.sel.len()),
            "Melt the picked commits into one, with a message you edit",
            why.as_deref(),
        ) {
            ui.ctx()
                .data_mut(|d| d.insert_temp(request_id(), EditorKind::SquashMany(m.sel.clone())));
        }
    }
}

fn submit(line: &Line, edit: Edit, confirm: Option<(&str, bool)>, actions: &mut Vec<Action>) {
    match plan(line, &edit) {
        Ok(p) => actions.push(action_for(line, p, confirm)),
        Err(e) => actions.push(Action::Notify(e, false)),
    }
}

/// The message editor (Edit message… / Squash selected…) of the active tab.
pub fn window(ctx: &egui::Context, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let request = ctx.data_mut(|d| {
        let k = d.get_temp::<EditorKind>(request_id());
        d.remove::<EditorKind>(request_id());
        k
    });
    if let Some(kind) = request {
        open_editor(tab, kind);
    }
    if let Some(oid) = tab.rewrite.demo_menu {
        egui::Area::new(egui::Id::unique("rewrite_demo_menu"))
            .fixed_pos(pos2(560.0, 230.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(220.0);
                    menu(ui, &oid.to_string(), &mut Vec::new());
                    crate::bisect::menu(ui, &oid.to_string(), &mut Vec::new());
                });
            });
    }
    let Some(ed) = &mut tab.rewrite.editor else {
        return;
    };
    let line = tab
        .rewrite
        .cache
        .as_ref()
        .map(|c| c.1.clone())
        .unwrap_or_default();
    let p = theme::palette(ctx.global_style().visuals.dark_mode);
    let mut close = false;
    let mut save = false;
    let preview = match &ed.kind {
        EditorKind::Reword(o) => plan(&line, &Edit::Reword(*o, ed.message.clone())),
        EditorKind::SquashMany(v) => plan(&line, &Edit::SquashMany(v.clone(), ed.message.clone())),
    };
    egui::Modal::new(egui::Id::unique("rewrite_editor")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.heading(match &ed.kind {
            EditorKind::Reword(_) => "Edit commit message".to_string(),
            EditorKind::SquashMany(v) => format!("Squash {} commits", v.len()),
        });
        ui.add_space(4.0);
        for (sha, subj) in ed.list.iter().take(8) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(sha).monospace().color(p.accent_hover));
                ui.add(egui::Label::new(RichText::new(subj).color(p.subtext)).truncate());
            });
        }
        if ed.list.len() > 8 {
            ui.label(
                RichText::new(format!("… and {} more", ed.list.len() - 8))
                    .small()
                    .color(p.faint),
            );
        }
        ui.add_space(6.0);
        let r = ui.add(
            egui::TextEdit::multiline(&mut ed.message)
                .desired_rows(8)
                .desired_width(f32::INFINITY)
                .hint_text("Subject line\n\nWhat changed and why"),
        );
        if ed.focus {
            r.request_focus();
            ed.focus = false;
        }
        let subj = ed.message.lines().next().unwrap_or("").chars().count();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Subject: {subj} characters"))
                    .small()
                    .color(if subj > 72 { p.orange } else { p.faint }),
            );
        });
        ui.add_space(4.0);
        match &preview {
            Ok(pl) => {
                let text = if matches!(pl.op, Op::AmendMessage(_)) {
                    format!(
                        "Amends the last commit's message only — staged changes stay staged. {} \
                         undoes it.",
                        theme::shortcut("Z")
                    )
                } else {
                    rewrites_text(pl.rewritten.len())
                };
                ui.label(RichText::new(text).small().color(p.subtext));
                if pl.rewritten.iter().any(|o| line.is_pushed(*o)) {
                    ui.label(RichText::new(format!("⚠ {PUSHED}")).small().color(p.orange));
                }
            }
            Err(e) => {
                let unchanged = e.contains("didn't change");
                ui.label(RichText::new(e).small().color(if unchanged {
                    p.faint
                } else {
                    p.orange
                }));
            }
        }
        if let Some(e) = &ed.error {
            ui.label(RichText::new(e).color(p.red));
        }
        ui.add_space(10.0);
        let key = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        ui.horizontal(|ui| {
            let label = match &ed.kind {
                EditorKind::Reword(_) => "Save",
                EditorKind::SquashMany(_) => "Squash",
            };
            let label = format!("{label}  ({})", theme::shortcut("Enter"));
            if theme::primary_button(ui, &label, preview.is_ok()).clicked()
                || (key && preview.is_ok())
            {
                save = true;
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
    if save {
        // plan again from the repository as it is now
        let fresh = line_now(tab);
        let Some(ed) = &mut tab.rewrite.editor else {
            return;
        };
        let edit = match &ed.kind {
            EditorKind::Reword(o) => Edit::Reword(*o, ed.message.clone()),
            EditorKind::SquashMany(v) => Edit::SquashMany(v.clone(), ed.message.clone()),
        };
        match plan(&fresh, &edit) {
            Ok(pl) => {
                actions.push(action_for(&fresh, pl, None));
                close = true;
                tab.commit_sel.clear();
            }
            Err(e) => ed.error = Some(e),
        }
    }
    if close {
        tab.rewrite.editor = None;
    }
}

fn line_now(tab: &RepoTab) -> Line {
    line(&tab.repo.repo, MAX_LINE).unwrap_or_default()
}

fn open_editor(tab: &mut RepoTab, kind: EditorKind) {
    let line = line_now(tab);
    let short = |r: &Row| {
        (
            r.oid.to_string()[..7].to_string(),
            r.message.lines().next().unwrap_or("").to_string(),
        )
    };
    let (list, message) = match &kind {
        EditorKind::Reword(o) => match line.pos(*o) {
            Some(i) => (vec![short(&line.rows[i])], line.rows[i].message.clone()),
            None => return,
        },
        EditorKind::SquashMany(v) => {
            // oldest first, like the combined message
            let mut rows: Vec<&Row> = line.rows.iter().filter(|r| v.contains(&r.oid)).collect();
            rows.reverse();
            let msg = rows
                .iter()
                .map(|r| r.message.trim_end())
                .collect::<Vec<_>>()
                .join("\n\n");
            (rows.iter().map(|r| short(r)).collect(), msg)
        }
    };
    tab.rewrite.editor = Some(Editor {
        kind,
        list,
        message,
        focus: true,
        error: None,
    });
}

/// Per History row (inside the list's scroll area): start dragging an editable commit, and
/// while one is dragged, mark where it would land.
pub fn drag_row(ui: &egui::Ui, resp: &egui::Response, rect: Rect, oid: Oid, st: &mut TabState) {
    let Some(line) = st.line() else {
        return;
    };
    if resp.drag_started_by(egui::PointerButton::Primary)
        && line.pos(oid).is_some()
        && blocked_now(ui).is_none()
    {
        st.drag = Some(Drag {
            oid,
            target: None,
            scrolled: false,
        });
    }
    let Some(drag) = &mut st.drag else {
        return;
    };
    let Some(ptr) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    // keep scrolling while the pointer is near the list's top / bottom edge
    let clip = ui.clip_rect();
    if !drag.scrolled {
        let edge = 28.0;
        let dy = if ptr.y < clip.top() + edge {
            12.0
        } else if ptr.y > clip.bottom() - edge {
            -12.0
        } else {
            0.0
        };
        if dy != 0.0 {
            ui.scroll_with_delta(vec2(0.0, dy));
            ui.ctx().request_repaint();
        }
        drag.scrolled = true;
    }
    if ptr.y < rect.top() || ptr.y >= rect.bottom() {
        return;
    }
    drag.target = line.pos(oid).map(|j| {
        if ptr.y < rect.center().y {
            (j, rect.top(), rect)
        } else {
            (j + 1, rect.bottom(), rect)
        }
    });
}

fn blocked_now(ui: &egui::Ui) -> Option<String> {
    ui.ctx()
        .data(|d| d.get_temp::<MenuCtx>(menu_id()))
        .and_then(|m| m.blocked)
}

/// The newest-first index a commit at `from` ends up at when dropped in `gap`, if it moves.
pub fn drop_index(from: usize, gap: usize) -> Option<usize> {
    if gap == from || gap == from + 1 {
        None
    } else if gap > from {
        Some(gap - 1)
    } else {
        Some(gap)
    }
}

/// After the History rows: paint the drop marker + the dragged commit, and act on release.
pub fn drag_end(ui: &egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let Some(drag) = &mut tab.rewrite.drag else {
        return;
    };
    drag.scrolled = false;
    let Some(line) = tab.rewrite.cache.as_ref().map(|c| c.1.clone()) else {
        tab.rewrite.drag = None;
        return;
    };
    let Some(from) = line.pos(drag.oid) else {
        tab.rewrite.drag = None;
        return;
    };
    let p = pal(ui);
    // the pointer left the rows (marker from an earlier frame) → no target
    let ptr = ui.ctx().pointer_latest_pos();
    if drag
        .target
        .is_some_and(|(_, _, r)| ptr.is_none_or(|p| !r.contains(p)))
    {
        drag.target = None;
    }
    let to = drag.target.and_then(|(gap, _, _)| drop_index(from, gap));
    if let (Some((_, y, rect)), Some(_)) = (drag.target, to) {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("rewrite_drop_marker"),
        ));
        painter.line_segment(
            [pos2(rect.left() + 4.0, y), pos2(rect.right() - 4.0, y)],
            Stroke::new(2.5, p.accent),
        );
        painter.circle_filled(pos2(rect.left() + 6.0, y), 4.0, p.accent);
    }
    ui.ctx().set_cursor_icon(if to.is_some() {
        egui::CursorIcon::Grabbing
    } else {
        egui::CursorIcon::NoDrop
    });
    if let Some(ptr) = ui.ctx().pointer_latest_pos() {
        let label = subject(&line.rows[from]);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("rewrite_drag_label"),
        ));
        let g = painter.layout_no_wrap(label, FontId::proportional(12.5), p.text_strong);
        let r = Rect::from_min_size(ptr + vec2(14.0, 6.0), g.size() + vec2(16.0, 8.0));
        painter.rect_filled(r, 6.0, p.raised);
        painter.rect_stroke(r, 6.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
        painter.galley(r.min + vec2(8.0, 4.0), g, p.text_strong);
    }
    let released = ui.input(|i| !i.pointer.any_down());
    if !released {
        return;
    }
    let oid = drag.oid;
    tab.rewrite.drag = None;
    if let Some(to) = to {
        tab.commit_sel.clear();
        submit(
            &line,
            Edit::Move(oid, to),
            Some(("Move commit", false)),
            actions,
        );
    }
}

/// Debug `FOXGIT_DEMO` hooks: `reword:<rev>` (message editor), `squashsel:<rev>+<rev>…`
/// (commits picked + the squash editor), `commitsel:<rev>+<rev>…` (picked only),
/// `rewritemenu:<rev>` (the menu items, shown open).
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, key: &str, arg: &str) {
    let revs = |t: &RepoTab| -> Vec<Oid> {
        arg.split('+')
            .filter_map(|r| t.repo.repo.revparse_single(r).ok().map(|o| o.id()))
            .collect()
    };
    let picked = revs(tab);
    match key {
        "reword" => {
            if let Some(o) = picked.first() {
                open_editor(tab, EditorKind::Reword(*o));
            }
        }
        "squashsel" | "commitsel" => {
            tab.commit_sel = picked.clone();
            if key == "squashsel" {
                open_editor(tab, EditorKind::SquashMany(picked));
            }
        }
        "rewritemenu" => tab.rewrite.demo_menu = picked.first().copied(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(b: u8) -> Oid {
        Oid::from_bytes(&[b; 20]).unwrap()
    }

    /// Commits 5 (HEAD) … 1, `1` being the root unless `below`.
    fn line_of(n: u8, below: Option<Oid>) -> Line {
        Line {
            rows: (1..=n)
                .rev()
                .map(|b| Row {
                    oid: oid(b),
                    act: Act::Pick,
                    message: format!("c{b}"),
                    new_message: None,
                    author: "T".into(),
                })
                .collect(),
            below,
            merge: below,
            pushed_from: None,
        }
    }

    fn todo_of(p: &Plan) -> (String, String, Vec<String>) {
        match &p.op {
            Op::RebaseInteractive {
                base,
                todo,
                messages,
            } => (base.clone(), todo.clone(), messages.clone()),
            other => panic!("not a rebase: {other:?}"),
        }
    }

    #[test]
    fn plans_each_edit() {
        let l = line_of(5, None);
        let (o1, o2, o3, o4, o5) = (oid(1), oid(2), oid(3), oid(4), oid(5));
        // reword HEAD = amend; an older commit = rebase from its parent with an exec
        let p = plan(&l, &Edit::Reword(o5, "New".into())).unwrap();
        assert_eq!(p.op, Op::AmendMessage("New".into()));
        let p = plan(&l, &Edit::Reword(o3, "Three!\n".into())).unwrap();
        let (base, todo, msgs) = todo_of(&p);
        assert_eq!(base, o2.to_string());
        assert_eq!(
            todo,
            format!(
                "pick {o3}\nexec git commit --amend --no-verify -q -F {{MSG0}}\npick {o4}\npick {o5}\n"
            )
        );
        assert_eq!(msgs, ["Three!"]);
        assert_eq!(p.rewritten, [o3, o4, o5]);
        assert!(plan(&l, &Edit::Reword(o3, "c3".into())).is_err());
        assert!(plan(&l, &Edit::Reword(o3, "  ".into())).is_err());
        // squash 4 into 3: both messages, set explicitly
        let p = plan(&l, &Edit::Squash(o4)).unwrap();
        let (base, todo, msgs) = todo_of(&p);
        assert_eq!(base, o2.to_string());
        assert_eq!(
            todo,
            format!(
                "pick {o3}\nfixup {o4}\nexec git commit --amend --no-verify -q -F {{MSG0}}\npick {o5}\n"
            )
        );
        assert_eq!(msgs, ["c3\n\nc4"]);
        // fixup keeps the parent's message
        let (_, todo, msgs) = todo_of(&plan(&l, &Edit::Fixup(o4)).unwrap());
        assert_eq!(todo, format!("pick {o3}\nfixup {o4}\npick {o5}\n"));
        assert!(msgs.is_empty());
        // into the root's parent: there is none
        assert!(plan(&l, &Edit::Fixup(o1)).is_err());
        // squash 2 into the root → --root
        let (base, _, _) = todo_of(&plan(&l, &Edit::Fixup(o2)).unwrap());
        assert_eq!(base, "--root");
        // drop an older commit
        let p = plan(&l, &Edit::Drop(o2)).unwrap();
        let (base, todo, _) = todo_of(&p);
        assert_eq!(base, o1.to_string());
        assert_eq!(
            todo,
            format!("drop {o2}\npick {o3}\npick {o4}\npick {o5}\n")
        );
        // drop HEAD: its parent is replayed unchanged, only HEAD is rewritten
        let p = plan(&l, &Edit::Drop(o5)).unwrap();
        let (base, todo, _) = todo_of(&p);
        assert_eq!(base, o3.to_string());
        assert_eq!(todo, format!("pick {o4}\ndrop {o5}\n"));
        assert_eq!(p.rewritten, [o5]);
        // move up / down = swaps
        let (base, todo, _) = todo_of(&plan(&l, &Edit::MoveUp(o3)).unwrap());
        assert_eq!(base, o2.to_string());
        assert_eq!(todo, format!("pick {o4}\npick {o3}\npick {o5}\n"));
        let (base, todo, _) = todo_of(&plan(&l, &Edit::MoveDown(o3)).unwrap());
        assert_eq!(base, o1.to_string());
        assert_eq!(
            todo,
            format!("pick {o3}\npick {o2}\npick {o4}\npick {o5}\n")
        );
        assert!(plan(&l, &Edit::MoveUp(o5)).is_err());
        assert!(plan(&l, &Edit::MoveDown(o1)).is_err());
        // drag HEAD down to the second place from the bottom
        let p = plan(&l, &Edit::Move(o5, 3)).unwrap();
        let (base, todo, _) = todo_of(&p);
        assert_eq!(base, o1.to_string());
        assert_eq!(
            todo,
            format!("pick {o5}\npick {o2}\npick {o3}\npick {o4}\n")
        );
        assert!(p.summary.contains("below “c2”"), "{}", p.summary);
        // squash selected (order of picking doesn't matter)
        let p = plan(&l, &Edit::SquashMany(vec![o4, o2, o3], "All".into())).unwrap();
        let (base, todo, msgs) = todo_of(&p);
        assert_eq!(base, o1.to_string());
        assert_eq!(
            todo,
            format!(
                "pick {o2}\nfixup {o3}\nfixup {o4}\nexec git commit --amend --no-verify -q -F {{MSG0}}\npick {o5}\n"
            )
        );
        assert_eq!(msgs, ["All"]);
        assert!(plan(&l, &Edit::SquashMany(vec![o4, o2], "x".into())).is_err());
        assert!(plan(&l, &Edit::SquashMany(vec![o4], "x".into())).is_err());
    }

    #[test]
    fn edge_cases_of_the_line() {
        // the line stopped at a merge: its oldest commit can't melt into the merge
        let m = oid(9);
        let l = line_of(2, Some(m));
        assert!(plan(&l, &Edit::Squash(oid(1)))
            .unwrap_err()
            .contains("merge"));
        let (base, _, _) = todo_of(&plan(&l, &Edit::Reword(oid(1), "x".into())).unwrap());
        assert_eq!(base, m.to_string());
        // a lone HEAD on top of a merge is dropped with a reset
        let l = line_of(1, Some(m));
        assert_eq!(
            plan(&l, &Edit::Drop(oid(1))).unwrap().op,
            Op::ResetTo {
                commit: m.to_string(),
                mode: "keep".into()
            }
        );
        // the only commit of a repository
        assert!(plan(&line_of(1, None), &Edit::Drop(oid(1))).is_err());
        // not in the line
        assert!(plan(&l, &Edit::Reword(m, "x".into())).is_err());
        assert!(l.not_editable(m).contains("Merge"));
    }

    #[test]
    fn pushed_commits_and_drop_positions() {
        let mut l = line_of(5, None);
        l.pushed_from = first_true(5, |i| i >= 3);
        assert_eq!(l.pushed_from, Some(3));
        assert!(l.is_pushed(oid(2)) && !l.is_pushed(oid(3)));
        assert_eq!(first_true(4, |_| false), None);
        assert_eq!(first_true(4, |_| true), Some(0));
        // a plan touching only unpushed commits runs straight away …
        let p = plan(&l, &Edit::Fixup(oid(5))).unwrap();
        assert!(matches!(action_for(&l, p, None), Action::Run(_)));
        // … one touching pushed ones asks
        let p = plan(&l, &Edit::Reword(oid(2), "x".into())).unwrap();
        assert!(matches!(
            action_for(&l, p, None),
            Action::Dialog(Dialog::Confirm { danger: true, .. })
        ));
        // gaps: 0 = above HEAD; dropping right above or below itself changes nothing
        assert_eq!(drop_index(2, 2), None);
        assert_eq!(drop_index(2, 3), None);
        assert_eq!(drop_index(2, 0), Some(0));
        assert_eq!(drop_index(2, 5), Some(4));
        assert_eq!(drop_index(0, 2), Some(1));
    }
}
