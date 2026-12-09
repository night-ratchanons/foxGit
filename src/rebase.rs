//! Interactive rebase (History → right-click a commit → Interactive rebase…): the commits after
//! it, oldest first, each picked / reworded / squashed / fixed up / dropped and reordered, then
//! `Op::RebaseInteractive` runs a real `git rebase -i` with FoxLayers's todo (`sequence.editor`
//! copies it in). A new message is set with an `exec git commit --amend -F` after the commit's
//! group, so it is exactly what was typed. Conflicts stop like any rebase (Continue / Abort).

use crate::git::Op;
use crate::theme;
use eframe::egui;
use egui::{RichText, Stroke};
use git2::{Oid, Repository};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Pick,
    Squash,
    Fixup,
    Drop,
}

impl Act {
    const ALL: [Act; 4] = [Act::Pick, Act::Squash, Act::Fixup, Act::Drop];
    fn word(self) -> &'static str {
        match self {
            Act::Pick => "pick",
            Act::Squash => "squash",
            Act::Fixup => "fixup",
            Act::Drop => "drop",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Act::Pick => "Keep the commit",
            Act::Squash => "Melt into the commit above, keeping both messages",
            Act::Fixup => "Melt into the commit above, keeping only its message",
            Act::Drop => "Remove the commit",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub oid: Oid,
    pub act: Act,
    /// The commit's message.
    pub message: String,
    /// A new message (reword), if edited.
    pub new_message: Option<String>,
    pub author: String,
}

/// The todo text and the messages its `exec` lines read (`{MSG0}`, `{MSG1}` … are replaced by
/// file paths). Rows are oldest first.
pub fn todo(rows: &[Row]) -> Result<(String, Vec<String>), String> {
    let mut lines = Vec::new();
    let mut msgs = Vec::new();
    // the message of the group being built (its first pick), to set after its last squash/fixup
    let mut pending: Option<String> = None;
    let mut have_pick = false;
    for r in rows {
        match r.act {
            Act::Drop => {
                lines.push(format!("drop {}", r.oid));
                continue;
            }
            Act::Pick => {
                if let Some(m) = pending.take() {
                    lines.push(format!(
                        "exec git commit --amend --no-verify -q -F {{MSG{}}}",
                        msgs.len()
                    ));
                    msgs.push(m);
                }
                have_pick = true;
                pending = r
                    .new_message
                    .clone()
                    .filter(|m| m.trim() != r.message.trim());
            }
            Act::Squash | Act::Fixup => {
                if !have_pick {
                    return Err("The first commit can't be squashed — there's nothing above it to melt into.".into());
                }
            }
        }
        lines.push(format!("{} {}", r.act.word(), r.oid));
    }
    if let Some(m) = pending.take() {
        lines.push(format!(
            "exec git commit --amend --no-verify -q -F {{MSG{}}}",
            msgs.len()
        ));
        msgs.push(m);
    }
    if !rows.iter().any(|r| r.act != Act::Drop) {
        return Err("Every commit is dropped — use Reset instead.".into());
    }
    Ok((lines.join("\n") + "\n", msgs))
}

/// Commits after `base` up to HEAD, oldest first (merges are left out, like `git rebase -i`).
pub fn rows(repo: &Repository, base: Oid) -> Result<Vec<Row>, String> {
    let e = |e: git2::Error| e.message().to_string();
    let head = repo.head().and_then(|h| h.peel_to_commit()).map_err(e)?;
    if head.id() == base {
        return Err("That's the newest commit — pick an older one.".into());
    }
    if !repo.graph_descendant_of(head.id(), base).map_err(e)? {
        return Err("That commit isn't in the current branch's history.".into());
    }
    let mut walk = repo.revwalk().map_err(e)?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
        .map_err(e)?;
    walk.push(head.id()).map_err(e)?;
    walk.hide(base).map_err(e)?;
    let mut out = Vec::new();
    for oid in walk.flatten() {
        let c = repo.find_commit(oid).map_err(e)?;
        if c.parent_count() > 1 {
            continue;
        }
        out.push(Row {
            oid,
            act: Act::Pick,
            message: c.message().ok().unwrap_or("").trim_end().to_string(),
            new_message: None,
            author: c.author().name().unwrap_or("").to_string(),
        });
        if out.len() > 500 {
            return Err("More than 500 commits — pick a newer commit.".into());
        }
    }
    Ok(out)
}

pub struct Editor {
    pub repo: std::path::PathBuf,
    base: String,
    rows: Vec<Row>,
    editing: Option<usize>,
    error: Option<String>,
}

impl Editor {
    pub fn open(path: &std::path::Path, base: &str) -> Result<Self, String> {
        let repo = Repository::open(path).map_err(|e| e.message().to_string())?;
        let oid = Oid::from_str(base).map_err(|e| e.message().to_string())?;
        Ok(Self {
            repo: path.to_path_buf(),
            base: base.to_string(),
            rows: rows(&repo, oid)?,
            editing: None,
            error: None,
        })
    }

    /// `Some(Some(op))` = start, `Some(None)` = closed.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Option<Op>> {
        let p = theme::palette(ctx.global_style().visuals.dark_mode);
        let mut open = true;
        let mut start = false;
        let mut cancel = false;
        let check = todo(&self.rows);
        egui::Window::new("Interactive rebase")
            .open(&mut open)
            .default_size([760.0, 520.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} commits after {} — oldest at the top. Reorder with ↑ ↓, double-click a \
                         message to reword it.",
                        self.rows.len(),
                        &self.base[..7.min(self.base.len())]
                    ))
                    .small()
                    .color(p.subtext),
                );
                ui.add_space(6.0);
                let mut swap: Option<(usize, usize)> = None;
                let n = self.rows.len();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height(ui.available_height() - 60.0)
                    .show(ui, |ui| {
                        for i in 0..n {
                            let r = &mut self.rows[i];
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(i > 0, egui::Button::new("↑").small())
                                    .clicked()
                                {
                                    swap = Some((i, i - 1));
                                }
                                if ui
                                    .add_enabled(i + 1 < n, egui::Button::new("↓").small())
                                    .clicked()
                                {
                                    swap = Some((i, i + 1));
                                }
                                egui::ComboBox::from_id_salt(("rebase_act", i))
                                    .selected_text(r.act.word())
                                    .width(78.0)
                                    .show_ui(ui, |ui| {
                                        for a in Act::ALL {
                                            ui.selectable_value(&mut r.act, a, a.word())
                                                .on_hover_text(a.hint());
                                        }
                                    });
                                let color = match r.act {
                                    Act::Drop => p.faint,
                                    Act::Squash | Act::Fixup => p.subtext,
                                    Act::Pick => p.text_strong,
                                };
                                ui.label(
                                    RichText::new(&r.oid.to_string()[..7])
                                        .monospace()
                                        .color(p.accent_hover),
                                );
                                let shown = r
                                    .new_message
                                    .as_deref()
                                    .unwrap_or(&r.message)
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                                    .to_string();
                                let mut text = RichText::new(shown).color(color);
                                if r.act == Act::Drop {
                                    text = text.strikethrough();
                                }
                                if r.new_message.is_some() {
                                    text = text.italics();
                                }
                                let resp = ui
                                    .add(
                                        egui::Label::new(text)
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(format!(
                                        "{}\n\nDouble-click to reword",
                                        r.author
                                    ));
                                if resp.double_clicked() && r.act != Act::Drop {
                                    self.editing = Some(i);
                                    if r.new_message.is_none() {
                                        r.new_message = Some(r.message.clone());
                                    }
                                }
                            });
                            if self.editing == Some(i) {
                                let r = &mut self.rows[i];
                                if let Some(m) = &mut r.new_message {
                                    ui.add(
                                        egui::TextEdit::multiline(m)
                                            .desired_rows(3)
                                            .desired_width(f32::INFINITY),
                                    );
                                }
                                ui.horizontal(|ui| {
                                    if ui.small_button("Done").clicked() {
                                        self.editing = None;
                                    }
                                    if ui.small_button("Keep the old message").clicked() {
                                        r.new_message = None;
                                        self.editing = None;
                                    }
                                });
                            }
                        }
                    });
                if let Some((a, b)) = swap {
                    self.rows.swap(a, b);
                    self.editing = None;
                }
                ui.add_space(8.0);
                if let Err(e) = &check {
                    ui.label(RichText::new(e).color(p.orange));
                }
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(p.red));
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            check.is_ok(),
                            egui::Button::new(
                                RichText::new("Start rebase").strong().color(p.on_accent),
                            )
                            .fill(p.accent)
                            .stroke(Stroke::NONE)
                            .min_size(egui::vec2(0.0, 28.0)),
                        )
                        .on_hover_text(
                            "Rewrites these commits — uncommitted changes are stashed and put back",
                        )
                        .clicked()
                    {
                        start = true;
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 28.0)))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if start {
            if let Ok((todo, messages)) = check {
                return Some(Some(Op::RebaseInteractive {
                    base: self.base.clone(),
                    todo,
                    messages,
                }));
            }
        }
        (cancel || !open).then_some(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(b: u8, act: Act, msg: &str, new: Option<&str>) -> Row {
        Row {
            oid: Oid::from_bytes(&[b; 20]).unwrap(),
            act,
            message: msg.into(),
            new_message: new.map(String::from),
            author: "T".into(),
        }
    }

    #[test]
    fn builds_the_todo() {
        let a = Oid::from_bytes(&[1; 20]).unwrap();
        let (t, msgs) = todo(&[
            row(1, Act::Pick, "one", Some("One!")),
            row(2, Act::Fixup, "two", None),
            row(3, Act::Drop, "three", None),
            row(4, Act::Pick, "four", None),
            row(5, Act::Squash, "five", None),
        ])
        .unwrap();
        let b = Oid::from_bytes(&[2; 20]).unwrap();
        let c = Oid::from_bytes(&[3; 20]).unwrap();
        let d = Oid::from_bytes(&[4; 20]).unwrap();
        let e = Oid::from_bytes(&[5; 20]).unwrap();
        assert_eq!(
            t,
            format!(
                "pick {a}\nfixup {b}\ndrop {c}\nexec git commit --amend --no-verify -q -F {{MSG0}}\npick {d}\nsquash {e}\n"
            )
        );
        assert_eq!(msgs, ["One!"]);
        assert!(todo(&[row(1, Act::Squash, "x", None)]).is_err());
        assert!(todo(&[row(1, Act::Drop, "x", None)]).is_err());
        // an unchanged "new" message isn't a reword
        assert!(todo(&[row(1, Act::Pick, "x", Some("x"))])
            .unwrap()
            .1
            .is_empty());
    }
}
