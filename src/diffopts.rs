//! Diff display options, one set for every diff and saved with the app state: Unified / Split
//! layout, ignore whitespace (none / at end of line / changes in amount / all), visible
//! whitespace characters, tab width and syntax highlighting.
//!
//! The diff header gets the Unified | Split toggle and the ⋯ menu ([`header_controls`]),
//! Settings → Diff the same options ([`settings_grid`]). While whitespace is ignored the diff
//! isn't the real one, so hunk / line staging and discarding are off ([`ignored_note`]).

use crate::app::RepoTab;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Rect, RichText, Sense, Stroke};
use serde::{Deserialize, Serialize};
use std::sync::RwLock;

/// Which whitespace differences a diff leaves out (libgit2 diff options).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Whitespace {
    /// Every change, whitespace included.
    #[default]
    Exact,
    /// `ignore_whitespace_eol`: trailing whitespace.
    Eol,
    /// `ignore_whitespace_change` (`git diff -b`): changes in the amount of whitespace.
    Change,
    /// `ignore_whitespace` (`git diff -w`): all whitespace.
    All,
}

impl Whitespace {
    pub const ALL: [Whitespace; 4] = [
        Whitespace::Exact,
        Whitespace::Eol,
        Whitespace::Change,
        Whitespace::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Whitespace::Exact => "Don't ignore",
            Whitespace::Eol => "At end of line",
            Whitespace::Change => "Changes in amount",
            Whitespace::All => "All whitespace",
        }
    }

    /// The diff leaves something out.
    pub fn ignores(self) -> bool {
        self != Whitespace::Exact
    }

    pub fn apply(self, o: &mut git2::DiffOptions) {
        match self {
            Whitespace::Exact => {}
            Whitespace::Eol => {
                o.ignore_whitespace_eol(true);
            }
            Whitespace::Change => {
                o.ignore_whitespace_change(true);
            }
            Whitespace::All => {
                o.ignore_whitespace(true);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffPrefs {
    /// Side-by-side (old left, new right) instead of unified.
    pub split: bool,
    pub ignore_ws: Whitespace,
    /// Paint · for spaces, → for tabs, mark trailing whitespace and CR line endings.
    pub show_ws: bool,
    pub tab_width: u8,
    pub syntax: bool,
}

const DEFAULT: DiffPrefs = DiffPrefs {
    split: false,
    ignore_ws: Whitespace::Exact,
    show_ws: false,
    tab_width: 4,
    syntax: true,
};

impl Default for DiffPrefs {
    fn default() -> Self {
        DEFAULT
    }
}

static PREFS: RwLock<DiffPrefs> = RwLock::new(DEFAULT);

pub fn get() -> DiffPrefs {
    PREFS.read().map(|p| *p).unwrap_or(DEFAULT)
}

pub fn set(mut p: DiffPrefs) {
    p.tab_width = p.tab_width.clamp(1, 16);
    if let Ok(mut w) = PREFS.write() {
        *w = p;
    }
}

/// At start: the saved options, and the syntax set loaded on a thread.
pub fn init(saved: DiffPrefs) {
    set(saved);
    crate::highlight::warm_up();
}

/// Reloads the tab's diff when it was read with another Ignore-whitespace setting (changed in
/// the menu, in Settings or in another tab).
pub fn sync(tab: &mut RepoTab) {
    let want = get().ignore_ws;
    if matches!(&tab.diff, Some(Ok(d)) if d.ignore_ws != want) {
        tab.reload_diff();
    }
    #[cfg(debug_assertions)]
    if DEMO_SEL.load(std::sync::atomic::Ordering::Relaxed) && tab.line_sel.is_empty() {
        // refreshes after the demo hook (focus, watcher) clear the selection: pick again
        if let Some(Ok(d)) = &tab.diff {
            let picked = (0..d.lines.len()).filter(|&i| {
                d.lines[i].kind == crate::git::LineKind::Added
                    || d.lines[i].kind == crate::git::LineKind::Removed
            });
            tab.line_sel.extend(picked.take(2));
        }
    }
}

const TAB_WIDTHS: [u8; 3] = [2, 4, 8];

fn tab_width_picker(ui: &mut egui::Ui, p: &mut DiffPrefs) {
    let mut idx = TAB_WIDTHS
        .iter()
        .position(|w| *w == p.tab_width)
        .unwrap_or(1);
    // own id scope: several segmented controls share a window
    let changed = ui
        .push_id("diff_tab_width", |ui| {
            theme::segmented(ui, &["2", "4", "8"], &mut idx)
        })
        .inner;
    if changed {
        p.tab_width = TAB_WIDTHS[idx];
    }
}

/// Compact Unified | Split toggle (painted icons, the look of [`theme::segmented`]).
/// Returns true when it changed.
pub fn layout_toggle(ui: &mut egui::Ui, split: &mut bool) -> bool {
    let p = pal(ui);
    let seg = vec2(28.0, 20.0);
    let (rect, _) = ui.allocate_exact_size(vec2(seg.x * 2.0 + 4.0, seg.y + 4.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 7.0, p.surface0);
    let mut changed = false;
    for (i, is_split) in [false, true].into_iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(2.0 + i as f32 * seg.x, 2.0), seg);
        let resp = ui
            .interact(r, ui.scope_id().with(("diff_layout", i)), Sense::click())
            .on_hover_text(if is_split {
                "Split: old and new side by side"
            } else {
                "Unified: old and new lines in one column"
            });
        let on = *split == is_split;
        if on {
            painter.rect_filled(r, 5.0, p.surface2);
        } else if resp.hovered() {
            painter.rect_filled(r, 5.0, p.surface1);
        }
        let c = if on { p.text_strong } else { p.subtext };
        let icon = Rect::from_center_size(r.center(), vec2(14.0, 11.0));
        painter.rect_stroke(icon, 2.0, Stroke::new(1.2, c), egui::StrokeKind::Inside);
        let line = |x0: f32, x1: f32, y: f32| {
            painter.line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(1.2, c));
        };
        let (l, rr) = (icon.left() + 3.0, icon.right() - 3.0);
        for k in 0..2 {
            let y = icon.top() + 3.5 + k as f32 * 4.0;
            if is_split {
                line(l, icon.center().x - 1.5, y);
                line(icon.center().x + 1.5, rr, y);
            } else {
                line(l, rr, y);
            }
        }
        if is_split {
            painter.line_segment(
                [
                    pos2(icon.center().x, icon.top()),
                    pos2(icon.center().x, icon.bottom()),
                ],
                Stroke::new(1.2, c),
            );
        }
        if resp.clicked() && !on {
            *split = is_split;
            changed = true;
        }
    }
    changed
}

/// The diff header: the file path on the left, the caller's buttons on the right and the view
/// controls ([`header_controls`]) at the far right. When everything leaves the path less than
/// `min_path`, it takes two rows instead of spilling over the panel's edge: the path and the
/// view controls, then the buttons (wrapping when even they don't fit).
pub struct HeaderRow {
    id: &'static str,
    min_path: f32,
}

impl HeaderRow {
    pub fn new(id: &'static str) -> Self {
        HeaderRow { id, min_path: 0.0 }
    }

    pub fn min_path(mut self, width: f32) -> Self {
        self.min_path = width;
        self
    }

    pub fn show<R>(
        self,
        ui: &mut egui::Ui,
        left: impl FnOnce(&mut egui::Ui),
        right: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        // width the right side took last frame, laid out on one row
        let id = egui::Id::unique(("header_row", self.id));
        let need: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        let full = ui.available_width();
        let sides = || egui::containers::Sides::new().shrink_left().truncate();
        // unknown yet (first frame): the two-row layout never spills over
        if need == 0.0 || need + self.min_path > full {
            let (_, controls) = sides().show(ui, left, |ui| {
                header_controls(ui);
                ui.min_rect().width()
            });
            let row_h = ui.spacing().interact_size.y.max(24.0);
            let layout = egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true);
            let (r, size) = ui
                .allocate_ui_with_layout(vec2(full, row_h), layout, |ui| {
                    let r = right(ui);
                    (r, ui.min_rect().size())
                })
                .inner;
            if size.y < row_h * 1.6 {
                let gap = ui.spacing().item_spacing.x * 2.0 + 8.0;
                ui.data_mut(|d| d.insert_temp(id, size.x + controls + gap));
            }
            r
        } else {
            let (_, (r, w)) = sides().show(ui, left, |ui| {
                header_controls(ui);
                ui.separator();
                let r = right(ui);
                (r, ui.min_rect().width())
            });
            ui.data_mut(|d| d.insert_temp(id, w));
            r
        }
    }
}

/// Unified | Split toggle and the ⋯ options menu, for a right-to-left layout (the menu ends
/// up rightmost).
pub fn header_controls(ui: &mut egui::Ui) {
    let before = get();
    let mut p = before;
    let pl = pal(ui);
    let icon = RichText::new("⋯").strong();
    let icon = if p.ignore_ws.ignores() {
        icon.color(pl.orange)
    } else {
        icon
    };
    // stays open while options are toggled; closes on a click outside
    let config = egui::containers::menu::MenuConfig::new()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (resp, _) = egui::containers::menu::MenuButton::new(icon)
        .config(config)
        .ui(ui, |ui| {
            ui.set_min_width(230.0);
            ui.label(
                RichText::new("IGNORE WHITESPACE")
                    .small()
                    .strong()
                    .color(pl.faint),
            );
            for w in Whitespace::ALL {
                ui.radio_value(&mut p.ignore_ws, w, w.label());
            }
            ui.separator();
            ui.checkbox(&mut p.show_ws, "Show whitespace characters")
                .on_hover_text("· spaces, → tabs, trailing whitespace and CR line endings marked");
            ui.horizontal(|ui| {
                ui.label("Tab width");
                tab_width_picker(ui, &mut p);
            });
            ui.separator();
            ui.checkbox(&mut p.syntax, "Syntax highlighting");
        });
    #[cfg(debug_assertions)]
    if DEMO_MENU.swap(false, std::sync::atomic::Ordering::Relaxed) {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&resp));
    }
    resp.on_hover_text(if p.ignore_ws.ignores() {
        format!(
            "Diff options — ignoring whitespace: {}",
            p.ignore_ws.label().to_lowercase()
        )
    } else {
        "Diff options: whitespace, tab width, syntax highlighting".to_string()
    });
    layout_toggle(ui, &mut p.split);
    if p != before {
        set(p);
    }
}

/// Settings → Diff.
pub fn settings_grid(ui: &mut egui::Ui) {
    let before = get();
    let mut p = before;
    egui::Grid::new("settings_grid_diff")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Syntax highlighting");
            ui.checkbox(&mut p.syntax, "Colour code in diffs, blame and quick edit");
            ui.end_row();
            ui.label("Layout");
            let mut idx = usize::from(p.split);
            let changed = ui
                .push_id("diff_layout_setting", |ui| {
                    theme::segmented(ui, &["Unified", "Split"], &mut idx)
                })
                .inner;
            if changed {
                p.split = idx == 1;
            }
            ui.end_row();
            ui.label("Tab width");
            tab_width_picker(ui, &mut p);
            ui.end_row();
            ui.label("Ignore whitespace");
            egui::ComboBox::from_id_salt("settings_diff_ws")
                .selected_text(p.ignore_ws.label())
                .width(220.0)
                .show_ui(ui, |ui| {
                    for w in Whitespace::ALL {
                        ui.selectable_value(&mut p.ignore_ws, w, w.label());
                    }
                });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut p.show_ws, "Show whitespace characters");
            ui.end_row();
        });
    if p != before {
        set(p);
    }
}

/// A note under the header of a working-copy diff read with whitespace ignored: partial
/// staging would build patches from a diff that isn't the real one, so it's off.
pub fn ignored_note(ui: &mut egui::Ui, tab: &RepoTab) {
    let Some(Ok(d)) = &tab.diff else {
        return;
    };
    let working = matches!(
        tab.diff_target,
        Some(crate::git::DiffTarget::Staged { .. } | crate::git::DiffTarget::Unstaged { .. })
    );
    if !d.ignore_ws.ignores() {
        return;
    }
    let pl = pal(ui);
    let text = format!(
        "Ignoring whitespace ({}){}",
        d.ignore_ws.label().to_lowercase(),
        if working {
            " — hunk and line staging are off: stage or discard the whole file"
        } else {
            ""
        }
    );
    egui::containers::Sides::new()
        .shrink_left()
        .truncate()
        .show(
            ui,
            |ui| {
                ui.label(RichText::new(&text).small().color(pl.orange))
                    .on_hover_text(&text);
            },
            |ui| {
                if ui
                    .small_button("Show all changes")
                    .on_hover_text("Stop ignoring whitespace (⋯ menu)")
                    .clicked()
                {
                    set(DiffPrefs {
                        ignore_ws: Whitespace::Exact,
                        ..get()
                    });
                }
            },
        );
}

/// Dev only: open the ⋯ menu on the next frame (`FOXGIT_DEMO=diff:menu`).
#[cfg(debug_assertions)]
static DEMO_MENU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Dev only: keep two changed lines picked (`FOXGIT_DEMO=diff:sel`).
#[cfg(debug_assertions)]
static DEMO_SEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Dev only (`FOXGIT_DEMO=diff:<flags>`, flags joined by `+`): `split`, `unified`, `ws` (show
/// whitespace), `eol` / `amount` / `ignore` (ignore whitespace), `tab2` / `tab8`, `nosyntax`,
/// `light` (diff pane colours only), `menu` (the ⋯ menu open), `file=<path>` (working-copy
/// file), `commit=<rev>:<path>`, `sel` (pick two lines).
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab, ctx: &egui::Context, arg: &str) {
    use crate::git::DiffTarget;
    let mut p = get();
    let mut sel = false;
    for flag in arg.split('+') {
        match flag {
            "split" => p.split = true,
            "unified" => p.split = false,
            "ws" => p.show_ws = true,
            "eol" => p.ignore_ws = Whitespace::Eol,
            "amount" => p.ignore_ws = Whitespace::Change,
            "ignore" => p.ignore_ws = Whitespace::All,
            "tab2" => p.tab_width = 2,
            "tab8" => p.tab_width = 8,
            "nosyntax" => p.syntax = false,
            "light" => crate::theme::apply(ctx, false),
            "sel" => sel = true,
            "menu" => DEMO_MENU.store(true, std::sync::atomic::Ordering::Relaxed),
            _ => {
                if let Some(path) = flag.strip_prefix("file=") {
                    let path = path.to_string();
                    tab.view = crate::app::View::FileStatus;
                    let unstaged = tab.status.unstaged.iter().any(|f| f.path == path);
                    tab.diff_target = Some(if unstaged {
                        DiffTarget::Unstaged { path }
                    } else {
                        DiffTarget::Staged { path }
                    });
                } else if let Some((rev, path)) =
                    flag.strip_prefix("commit=").and_then(|s| s.split_once(':'))
                {
                    let oid = tab
                        .repo
                        .repo
                        .revparse_single(rev)
                        .and_then(|o| o.peel_to_commit())
                        .map(|c| c.id());
                    if let Ok(oid) = oid {
                        tab.view = crate::app::View::History;
                        tab.select_commit(oid);
                        tab.diff_target = Some(DiffTarget::Commit {
                            oid,
                            path: path.to_string(),
                        });
                    }
                }
            }
        }
    }
    set(p);
    tab.reload_diff();
    DEMO_SEL.store(sel, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{DiffTarget, LineKind, Repo};

    fn git(d: &std::path::Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn ignore_whitespace_options_shape_the_diff() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        git(d, &["init", "-q", "-b", "main"]);
        std::fs::write(d.join("a.txt"), "one two\nkeep\nfoo bar\nbaz\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "init"]);
        // trailing space / more inner spaces / a space where there was none / a real change
        std::fs::write(d.join("a.txt"), "one two \nkeep\nfoo   bar\nb az\nnew\n").unwrap();
        let repo = Repo::open(d).unwrap();
        let target = DiffTarget::Unstaged {
            path: "a.txt".into(),
        };
        let changed = |ws: Whitespace| {
            let fd = repo.diff_with(&target, 0, ws).unwrap();
            assert_eq!(fd.ignore_ws, ws);
            fd.lines
                .iter()
                .filter(|l| l.kind == LineKind::Added)
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            changed(Whitespace::Exact),
            ["one two ", "foo   bar", "b az", "new"]
        );
        assert_eq!(changed(Whitespace::Eol), ["foo   bar", "b az", "new"]);
        assert_eq!(changed(Whitespace::Change), ["b az", "new"]);
        assert_eq!(changed(Whitespace::All), ["new"]);
        // the plain diff is the exact one
        assert_eq!(repo.diff(&target, 0).unwrap().ignore_ws, Whitespace::Exact);
        // same content → same signature; another option → another one
        let a = repo.diff_with(&target, 3, Whitespace::Exact).unwrap();
        let b = repo.diff_with(&target, 3, Whitespace::Exact).unwrap();
        let c = repo.diff_with(&target, 3, Whitespace::All).unwrap();
        assert_eq!(a.sig, b.sig);
        assert_ne!(a.sig, c.sig);
    }

    #[test]
    fn prefs_load_from_old_and_partial_state() {
        // a saved state from before these options existed, and one with a single field
        let p: DiffPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p, DiffPrefs::default());
        let p: DiffPrefs = serde_json::from_str(r#"{"split":true}"#).unwrap();
        assert!(p.split && p.syntax && p.tab_width == 4);
        let p: DiffPrefs = serde_json::from_str(r#"{"ignore_ws":"Change"}"#).unwrap();
        assert_eq!(p.ignore_ws, Whitespace::Change);
    }
}
