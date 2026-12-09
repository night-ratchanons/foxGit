//! Commit box extras: message template (git's `commit.template` or a per-repository one,
//! prefilled when the box is empty), co-authors (`Co-authored-by:` trailers picked from the
//! history's authors), a Conventional Commits helper (type ▾, scope, breaking `!`) and commit
//! options (skip hooks, sign-off, sign, author). Message logic is pure and unit-tested.

use crate::app::{Action, RepoTab};
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use std::path::Path;

/// Extra `git commit` options (`Op::Commit::opts`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommitOpts {
    /// `--no-verify`: skip the pre-commit and commit-msg hooks.
    pub no_verify: bool,
    /// `-s`: add `Signed-off-by:`.
    pub signoff: bool,
    /// `-S`: GPG / SSH-sign this commit.
    pub sign: bool,
    /// `--author="Name <email>"`.
    pub author: Option<String>,
}

impl CommitOpts {
    pub fn args(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.no_verify {
            v.push("--no-verify".into());
        }
        if self.signoff {
            v.push("--signoff".into());
        }
        if self.sign {
            v.push("--gpg-sign".into());
        }
        if let Some(a) = self.author.as_ref().filter(|a| !a.trim().is_empty()) {
            v.push(format!("--author={}", a.trim()));
        }
        v
    }

    /// Short labels of what's on, for the Options button.
    pub fn labels(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.no_verify {
            v.push("no hooks".into());
        }
        if self.signoff {
            v.push("sign-off".into());
        }
        if self.sign {
            v.push("signed".into());
        }
        if let Some(a) = &self.author {
            v.push(format!("as {}", a.split(" <").next().unwrap_or(a)));
        }
        v
    }
}

/// `Name <email>` (what `--author` takes).
pub fn valid_author(s: &str) -> bool {
    let s = s.trim();
    match (s.find(" <"), s.strip_suffix('>')) {
        (Some(i), Some(_)) => {
            i > 0 && s.len() > i + 3 && !s[i + 2..s.len() - 1].contains(['<', '>'])
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Trailers
// ---------------------------------------------------------------------------

fn is_trailer(line: &str) -> bool {
    match line.split_once(": ") {
        Some((k, v)) => {
            !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !v.trim().is_empty()
        }
        None => false,
    }
}

/// The message has `key: value` (key compared case-insensitively, value exactly).
pub fn has_trailer(msg: &str, key: &str, value: &str) -> bool {
    msg.lines().any(|l| match l.split_once(": ") {
        Some((k, v)) => k.eq_ignore_ascii_case(key) && v.trim() == value.trim(),
        None => false,
    })
}

/// Add a `key: value` trailer: into the trailer block at the end if there is one, else after a
/// blank line. Nothing changes when it's there already.
pub fn add_trailer(msg: &str, key: &str, value: &str) -> String {
    if has_trailer(msg, key, value) {
        return msg.to_string();
    }
    let body = msg.trim_end();
    let line = format!("{key}: {}", value.trim());
    if body.is_empty() {
        return format!("\n\n{line}\n");
    }
    let paragraphs: Vec<&str> = body.split("\n\n").collect();
    let last = paragraphs.last().copied().unwrap_or("");
    let in_block = paragraphs.len() > 1 && last.lines().all(is_trailer);
    if in_block {
        format!("{body}\n{line}\n")
    } else {
        format!("{body}\n\n{line}\n")
    }
}

/// Remove a `key: value` trailer (and the blank line before an emptied trailer block).
pub fn remove_trailer(msg: &str, key: &str, value: &str) -> String {
    let kept: Vec<&str> = msg
        .lines()
        .filter(|l| match l.split_once(": ") {
            Some((k, v)) => !(k.eq_ignore_ascii_case(key) && v.trim() == value.trim()),
            None => true,
        })
        .collect();
    let mut out = kept.join("\n").trim_end().to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// Conventional Commits
// ---------------------------------------------------------------------------

pub const TYPES: &[(&str, &str)] = &[
    ("feat", "a new feature"),
    ("fix", "a bug fix"),
    ("docs", "documentation only"),
    ("refactor", "neither fixes a bug nor adds a feature"),
    ("test", "adding or fixing tests"),
    ("chore", "maintenance, tooling"),
    ("perf", "performance"),
    ("ci", "CI configuration"),
    ("build", "build system, dependencies"),
    ("style", "formatting, no code change"),
    ("revert", "reverts a commit"),
];

/// A subject split into its Conventional Commits parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conv {
    pub kind: String,
    pub scope: String,
    pub breaking: bool,
    pub rest: String,
}

/// `feat(ui)!: thing` → Conv { feat, ui, true, "thing" }; a subject without a type prefix →
/// only `rest`.
pub fn parse_conv(subject: &str) -> Conv {
    let plain = Conv {
        rest: subject.to_string(),
        ..Default::default()
    };
    let Some((head, rest)) = subject.split_once(':') else {
        return plain;
    };
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let (head, breaking) = match head.strip_suffix('!') {
        Some(h) => (h, true),
        None => (head, false),
    };
    let (kind, scope) = match head.split_once('(') {
        Some((k, s)) => match s.strip_suffix(')') {
            Some(s) if !s.contains(['(', ')']) => (k, s),
            _ => return plain,
        },
        None => (head, ""),
    };
    if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_lowercase()) {
        return plain;
    }
    Conv {
        kind: kind.into(),
        scope: scope.into(),
        breaking,
        rest: rest.into(),
    }
}

pub fn compose_conv(c: &Conv) -> String {
    if c.kind.is_empty() {
        return c.rest.clone();
    }
    let scope = c.scope.trim();
    format!(
        "{}{}{}: {}",
        c.kind,
        if scope.is_empty() {
            String::new()
        } else {
            format!("({scope})")
        },
        if c.breaking { "!" } else { "" },
        c.rest
    )
}

/// Most recent subjects use known Conventional Commits types (merges don't count).
pub fn looks_conventional<'a>(subjects: impl Iterator<Item = &'a str>) -> bool {
    let (mut n, mut yes) = (0, 0);
    for s in subjects
        .filter(|s| !s.starts_with("Merge ") && !s.starts_with("Revert \""))
        .take(30)
    {
        n += 1;
        let c = parse_conv(s);
        if TYPES.iter().any(|(t, _)| *t == c.kind) {
            yes += 1;
        }
    }
    n >= 4 && yes * 10 >= n * 6
}

/// Replace the first line of `msg`.
fn with_subject(msg: &str, subject: &str) -> String {
    match msg.split_once('\n') {
        Some((_, rest)) => format!("{subject}\n{rest}"),
        None => subject.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Template
// ---------------------------------------------------------------------------

/// The template text: the repository's own one (FoxLayers, per repository) first, else git's
/// `commit.template` (`~/` expanded, relative to the repository).
pub fn load_template(repo: &git2::Repository, workdir: &Path, own: Option<&str>) -> Option<String> {
    if let Some(t) = own.filter(|t| !t.trim().is_empty()) {
        return Some(t.to_string());
    }
    let path = repo.config().ok()?.get_path("commit.template").ok()?;
    let path = if path.is_relative() {
        workdir.join(path)
    } else {
        path
    };
    let text = std::fs::read_to_string(path).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

/// The template's comment lines git would strip in an editor (`#…`).
fn comment_lines(template: &str) -> Vec<&str> {
    template
        .lines()
        .filter(|l| l.trim_start().starts_with('#'))
        .collect()
}

/// The message to commit: the template's comment lines taken out (`git commit -F` keeps them).
pub fn final_message(msg: &str, template: Option<&str>) -> String {
    let comments = template.map(comment_lines).unwrap_or_default();
    let kept: Vec<&str> = msg.lines().filter(|l| !comments.contains(l)).collect();
    let mut out = kept.join("\n").trim().to_string();
    out.push('\n');
    out
}

/// The message is just the template, unedited (git aborts such a commit too).
pub fn is_unchanged_template(msg: &str, template: Option<&str>) -> bool {
    match template {
        Some(t) => final_message(msg, Some(t)).trim() == final_message(t, Some(t)).trim(),
        None => false,
    }
}

// ---------------------------------------------------------------------------
// State + widgets (commit box in views.rs)
// ---------------------------------------------------------------------------

/// (name, email, commits in the loaded history).
type Author = (String, String, usize);

/// Commit box extras of a tab (`RepoTab::wc.commit`).
#[derive(Default)]
pub struct BoxState {
    pub opts: CommitOpts,
    /// The repository's own template (set by the app from saved settings).
    pub own_template: Option<String>,
    /// The template in use (loaded when HEAD changes).
    pub template: Option<String>,
    /// HEAD the box last saw: a new one = a commit was made (or a checkout).
    head_seen: Option<Option<git2::Oid>>,
    amend_seen: bool,
    /// Conventional helper: user's choice (None = automatic).
    pub conventional: Option<bool>,
    conv_auto: Option<(usize, bool)>,
    /// Authors in the loaded history: (name, email, commits), cached per history.
    authors: Option<(usize, Option<git2::Oid>, Vec<Author>)>,
    pub author_query: String,
    pub author_edit: String,
}

impl BoxState {
    /// The template changed: load it again (and prefill an empty box) next frame.
    pub fn template_changed(&mut self) {
        self.head_seen = None;
    }

    fn authors(&mut self, tab_commits: &[crate::git::CommitInfo]) -> &[Author] {
        let key = (tab_commits.len(), tab_commits.first().map(|c| c.oid));
        if self.authors.as_ref().is_none_or(|a| (a.0, a.1) != key) {
            let mut map: std::collections::HashMap<(String, String), usize> = Default::default();
            for c in tab_commits {
                if !c.email.is_empty() && !c.author.is_empty() {
                    *map.entry((c.author.clone(), c.email.clone())).or_default() += 1;
                }
            }
            let mut v: Vec<Author> = map.into_iter().map(|((n, e), c)| (n, e, c)).collect();
            v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            self.authors = Some((key.0, key.1, v));
        }
        self.authors.as_ref().map(|a| a.2.as_slice()).unwrap_or(&[])
    }
}

/// Whether the Conventional Commits helper shows for this tab.
pub fn conventional_on(tab: &mut RepoTab) -> bool {
    if let Some(on) = tab.wc.commit.conventional {
        return on;
    }
    if let Some(t) = tab.team() {
        if let Some(re) = &t.commit_pattern {
            let s = re.as_str();
            if s.contains("feat") && s.contains("fix") {
                return true;
            }
        }
    }
    let n = tab.commits.len();
    if tab.wc.commit.conv_auto.is_none_or(|(len, _)| len != n) {
        let on = looks_conventional(tab.commits.iter().map(|c| c.summary.as_str()));
        tab.wc.commit.conv_auto = Some((n, on));
    }
    tab.wc.commit.conv_auto.is_some_and(|(_, on)| on)
}

/// Every frame before the message editor: a new HEAD resets the one-shot options and prefills
/// the template; then the Conventional Commits row when it's on.
pub fn before_editor(ui: &mut egui::Ui, tab: &mut RepoTab) {
    let head = tab.refs.head_oid;
    if tab.wc.commit.head_seen != Some(head) {
        if tab.wc.commit.head_seen.is_some() {
            // skipping hooks / another author is for one commit only
            tab.wc.commit.opts.no_verify = false;
            tab.wc.commit.opts.author = None;
        }
        tab.wc.commit.head_seen = Some(head);
        tab.wc.commit.template = load_template(
            &tab.repo.repo,
            &tab.path,
            tab.wc.commit.own_template.as_deref(),
        );
        if tab.commit_msg.trim().is_empty() && !tab.amend {
            if let Some(t) = &tab.wc.commit.template {
                tab.commit_msg = t.clone();
            }
        }
    }
    // Amend just ticked with the untouched template in the box: edit the last message instead
    if tab.amend && !tab.wc.commit.amend_seen && message_is_template(tab) {
        if let Some(m) = tab.repo.head_message() {
            tab.commit_msg = m;
        }
    }
    tab.wc.commit.amend_seen = tab.amend;
    if !conventional_on(tab) {
        return;
    }
    let p = pal(ui);
    let subject = tab.commit_msg.lines().next().unwrap_or("").to_string();
    let mut c = parse_conv(&subject);
    let before = c.clone();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        egui::ComboBox::from_id_salt(("wc_conv_type", tab.id))
            .selected_text(if c.kind.is_empty() {
                RichText::new("type").color(p.faint)
            } else {
                RichText::new(&c.kind).strong()
            })
            .width(90.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut c.kind, String::new(), "— none");
                for (t, desc) in TYPES {
                    ui.selectable_value(&mut c.kind, t.to_string(), *t)
                        .on_hover_text(*desc);
                }
            });
        ui.add_enabled(
            !c.kind.is_empty(),
            egui::TextEdit::singleline(&mut c.scope)
                .hint_text("scope")
                .desired_width(90.0),
        );
        ui.add_enabled(!c.kind.is_empty(), egui::Checkbox::new(&mut c.breaking, "breaking !"))
            .on_hover_text("A breaking change (adds ! after the type)");
        ui.label(
            RichText::new("Conventional Commits")
                .small()
                .color(p.faint),
        )
        .on_hover_text("Shown because recent commits follow it (or the team rule asks for it). Turn it off in Options ▾.");
    });
    if c != before {
        if c.kind.is_empty() {
            c.scope.clear();
            c.breaking = false;
        }
        tab.commit_msg = with_subject(&tab.commit_msg, &compose_conv(&c));
    }
}

/// "✚ Co-author" in the commit box header (right-to-left layout).
pub fn header_buttons(ui: &mut egui::Ui, tab: &mut RepoTab) {
    let n = tab
        .commit_msg
        .lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("co-authored-by: "))
        .count();
    let label = if n > 0 {
        format!("✚ Co-authors ({n})")
    } else {
        "✚ Co-author".into()
    };
    let r = ui
        .button(RichText::new(label).small())
        .on_hover_text("Credit someone else for this commit (Co-authored-by trailer)");
    let commits = std::mem::take(&mut tab.commits);
    egui::Popup::menu(&r)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(300.0);
            let p = pal(ui);
            ui.add(
                egui::TextEdit::singleline(&mut tab.wc.commit.author_query)
                    .hint_text("🔍 Name or email")
                    .desired_width(f32::INFINITY),
            )
            .request_focus();
            let q = tab.wc.commit.author_query.to_lowercase();
            let authors: Vec<(String, String, usize)> = tab
                .wc
                .commit
                .authors(&commits)
                .iter()
                .filter(|(n, e, _)| {
                    q.is_empty() || n.to_lowercase().contains(&q) || e.to_lowercase().contains(&q)
                })
                .take(200)
                .cloned()
                .collect();
            if authors.is_empty() {
                ui.label(RichText::new("No matching authors in the loaded history").color(p.faint));
            }
            egui::ScrollArea::vertical().max_height(260.0).show_rows(
                ui,
                22.0,
                authors.len(),
                |ui, range| {
                    for (name, email, count) in &authors[range] {
                        let value = format!("{name} <{email}>");
                        let on = has_trailer(&tab.commit_msg, "Co-authored-by", &value);
                        let text = format!("{} {name}  ·  {email}", if on { "☑" } else { "☐" });
                        if ui
                            .add_sized(
                                [ui.available_width(), 22.0],
                                egui::Button::selectable(on, text).truncate(),
                            )
                            .on_hover_text(format!("{count} commit(s)"))
                            .clicked()
                        {
                            tab.commit_msg = if on {
                                remove_trailer(&tab.commit_msg, "Co-authored-by", &value)
                            } else {
                                add_trailer(&tab.commit_msg, "Co-authored-by", &value)
                            };
                        }
                    }
                },
            );
            ui.label(
                RichText::new("Adds “Co-authored-by: Name <email>” to the message")
                    .small()
                    .color(p.faint),
            );
        });
    tab.commits = commits;
}

/// The "Options ▾" button next to Commit: skip hooks, sign-off, sign, author, helpers.
pub fn options_menu(ui: &mut egui::Ui, tab: &mut RepoTab, actions: &mut Vec<Action>) {
    let p = pal(ui);
    let on = tab.wc.commit.opts.labels();
    let text = if on.is_empty() {
        RichText::new("Options ▾")
    } else {
        RichText::new(format!("Options: {} ▾", on.join(", "))).color(p.accent_hover)
    };
    let r = ui.button(text).on_hover_text("Commit options");
    if !tab.status.staged.is_empty() && message_is_template(tab) {
        ui.label(
            RichText::new("Write a message — the template is unchanged")
                .small()
                .color(p.orange),
        );
    }
    let commits = std::mem::take(&mut tab.commits);
    egui::Popup::menu(&r)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(300.0);
            let o = &mut tab.wc.commit.opts;
            ui.checkbox(&mut o.no_verify, "Skip hooks (--no-verify)")
                .on_hover_text(
                    "Don't run pre-commit / commit-msg hooks — for the next commit only",
                );
            ui.checkbox(&mut o.signoff, "Sign-off (-s)")
                .on_hover_text("Adds “Signed-off-by: you” (Developer Certificate of Origin)");
            ui.checkbox(&mut o.sign, "Sign this commit (-S)")
                .on_hover_text(
                    "GPG / SSH signature with the key git is set up with (user.signingkey)",
                );
            ui.separator();
            ui.label(
                RichText::new("Author (for the next commit)")
                    .small()
                    .color(p.faint),
            );
            let st = &mut tab.wc.commit;
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut st.author_edit)
                        .hint_text("Name <email>")
                        .desired_width(200.0),
                );
                let ok = valid_author(&st.author_edit);
                if (ui.add_enabled(ok, egui::Button::new("Set")).clicked())
                    || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    st.opts.author = Some(st.author_edit.trim().to_string());
                }
            });
            if let Some(a) = st.opts.author.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Commits as {a}")).color(p.accent_hover));
                    if ui
                        .small_button("✕")
                        .on_hover_text("Back to your own identity")
                        .clicked()
                    {
                        st.opts.author = None;
                    }
                });
            }
            ui.menu_button("Pick from history", |ui| {
                let list: Vec<(String, String, usize)> =
                    st.authors(&commits).iter().take(30).cloned().collect();
                if list.is_empty() {
                    ui.label(RichText::new("No authors in the loaded history").color(p.faint));
                }
                for (n, e, _) in list {
                    if ui.button(format!("{n} <{e}>")).clicked() {
                        st.author_edit = format!("{n} <{e}>");
                        st.opts.author = Some(st.author_edit.clone());
                        ui.close();
                    }
                }
            });
            ui.separator();
            let mut conv = conventional_on_cached(st);
            if ui
                .checkbox(&mut conv, "Conventional Commits helper")
                .on_hover_text("type ▾ · scope · breaking ! above the message")
                .changed()
            {
                st.conventional = Some(conv);
            }
            if ui.button("Message template…").clicked() {
                actions.push(Action::Wc(super::WcAction::EditTemplate));
                ui.close();
            }
        });
    tab.commits = commits;
}

fn conventional_on_cached(st: &BoxState) -> bool {
    st.conventional
        .unwrap_or_else(|| st.conv_auto.is_some_and(|(_, on)| on))
}

/// The message to commit (template comments out) — used by the Commit button.
pub fn message_to_commit(tab: &RepoTab) -> String {
    final_message(&tab.commit_msg, tab.wc.commit.template.as_deref())
}

/// The box holds something worth committing (not just the untouched template).
pub fn message_ready(tab: &RepoTab) -> bool {
    !message_is_template(tab)
}

fn message_is_template(tab: &RepoTab) -> bool {
    is_unchanged_template(&tab.commit_msg, tab.wc.commit.template.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailers() {
        let co = "Co-authored-by";
        let a = "Ann <ann@x.io>";
        assert_eq!(
            add_trailer("Fix it", co, a),
            "Fix it\n\nCo-authored-by: Ann <ann@x.io>\n"
        );
        let m = add_trailer("Fix it\n\nBody text.\n", co, a);
        assert_eq!(
            m,
            "Fix it\n\nBody text.\n\nCo-authored-by: Ann <ann@x.io>\n"
        );
        // into the existing trailer block, no duplicates
        let m2 = add_trailer(&m, co, "Bob <b@x.io>");
        assert_eq!(
            m2,
            "Fix it\n\nBody text.\n\nCo-authored-by: Ann <ann@x.io>\nCo-authored-by: Bob <b@x.io>\n"
        );
        assert_eq!(add_trailer(&m2, "co-authored-by", a), m2);
        assert!(has_trailer(&m2, co, "Bob <b@x.io>"));
        // a subject that looks like a trailer is not a trailer block
        assert_eq!(
            add_trailer("fix: thing", co, a),
            "fix: thing\n\nCo-authored-by: Ann <ann@x.io>\n"
        );
        assert_eq!(
            add_trailer("", co, a),
            "\n\nCo-authored-by: Ann <ann@x.io>\n"
        );
        assert_eq!(
            remove_trailer(&m2, co, a),
            "Fix it\n\nBody text.\n\nCo-authored-by: Bob <b@x.io>\n"
        );
        assert_eq!(remove_trailer(&m, co, a), "Fix it\n\nBody text.\n");
    }

    #[test]
    fn conventional() {
        let c = parse_conv("feat(ui)!: dark mode");
        assert_eq!(
            c,
            Conv {
                kind: "feat".into(),
                scope: "ui".into(),
                breaking: true,
                rest: "dark mode".into()
            }
        );
        assert_eq!(compose_conv(&c), "feat(ui)!: dark mode");
        assert_eq!(parse_conv("Fix the build").rest, "Fix the build");
        assert_eq!(parse_conv("Fix: the build").kind, "", "types are lowercase");
        assert_eq!(parse_conv("note: (x)").kind, "note");
        let mut c = parse_conv("just words");
        c.kind = "fix".into();
        c.scope = " api ".into();
        assert_eq!(compose_conv(&c), "fix(api): just words");
        assert_eq!(with_subject("a\n\nbody", "b"), "b\n\nbody");
        let conv = [
            "feat: a",
            "fix(x): b",
            "Merge branch 'y'",
            "chore: c",
            "docs: d",
            "oops",
        ];
        assert!(looks_conventional(conv.iter().copied()));
        assert!(!looks_conventional(
            ["Add x", "Fix y", "feat: z", "More"].iter().copied()
        ));
        assert!(
            !looks_conventional(["feat: a"].iter().copied()),
            "too few to tell"
        );
    }

    #[test]
    fn templates_and_options() {
        let t = "\n\n# Why is this change needed?\n# Ticket: ABC-\n";
        assert!(is_unchanged_template(t, Some(t)));
        let edited = "Add login\n\n# Why is this change needed?\n# Ticket: ABC-\n";
        assert!(!is_unchanged_template(edited, Some(t)));
        assert_eq!(final_message(edited, Some(t)), "Add login\n");
        // a # line the user wrote stays
        assert_eq!(
            final_message("Fix\n\n#123 closes", Some(t)),
            "Fix\n\n#123 closes\n"
        );
        assert_eq!(final_message("Fix  \n", None), "Fix\n");

        let o = CommitOpts {
            no_verify: true,
            signoff: true,
            sign: true,
            author: Some(" Ann <ann@x.io> ".into()),
        };
        assert_eq!(
            o.args(),
            [
                "--no-verify",
                "--signoff",
                "--gpg-sign",
                "--author=Ann <ann@x.io>"
            ]
        );
        assert!(CommitOpts::default().args().is_empty());
        assert!(valid_author("Ann Lee <ann@x.io>"));
        assert!(!valid_author("ann@x.io"));
        assert!(!valid_author("<a@b>"));
        assert!(!valid_author("Ann <>"));
    }

    #[test]
    fn reads_commit_template_config() {
        let t = crate::wc::ops::tests::setup();
        let d = t.path();
        std::fs::write(d.join(".gitmessage"), "Subject\n\n# explain why\n").unwrap();
        crate::wc::ops::tests::git(d, &["config", "commit.template", ".gitmessage"]);
        let repo = git2::Repository::open(d).unwrap();
        assert_eq!(
            load_template(&repo, d, None).as_deref(),
            Some("Subject\n\n# explain why\n")
        );
        assert_eq!(
            load_template(&repo, d, Some("Own\n")).as_deref(),
            Some("Own\n")
        );
    }
}
