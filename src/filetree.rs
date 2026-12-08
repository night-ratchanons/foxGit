//! Changes as a tree (List | Tree toggle above the Staged list): the Staged / Unstaged files
//! grouped by folder, single-child folder chains compacted (`src/app/`), folder rows with file
//! counts that expand / collapse and stage / unstage / discard everything below them. Rows have
//! one height and only the visible ones are painted, so big working copies stay fast.
//!
//! [`rows`] (pure) is also what the agent chats' Files tab shows.

use crate::app::{Action, Dialog, RepoTab};
use crate::git::{ChangeKind, DiffTarget, FileChange, Op};
use crate::theme::{self, pal};
use crate::views;
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense};
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const ROW_H: f32 = 24.0;
const INDENT: f32 = 14.0;

static TREE: AtomicBool = AtomicBool::new(false);

/// The Changes lists show folders (saved in the app state, see `Saved::changes_tree`).
pub fn tree_mode() -> bool {
    TREE.load(Ordering::Relaxed)
}

pub fn set_tree_mode(on: bool) {
    TREE.store(on, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// Tree building (pure)
// ---------------------------------------------------------------------------

/// One row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// A folder; a chain of folders that hold nothing but one folder is one row (`src/app/`).
    Folder {
        /// `src/app` (no trailing slash) — also the key of its open / closed state.
        path: String,
        /// `app/` or, compacted, `src/app/`.
        label: String,
        depth: usize,
        /// Files anywhere below it.
        files: usize,
        open: bool,
    },
    /// The `index`-th path given to [`rows`].
    File { index: usize, depth: usize },
}

#[derive(Default)]
struct Node {
    dirs: BTreeMap<String, Node>,
    /// (name, index)
    files: Vec<(String, usize)>,
    count: usize,
}

/// Rows of the tree of `paths` (`/`-separated): folders first, then files, each sorted by
/// name; the contents of folders whose path is in `collapsed` are left out.
pub fn rows<'a>(paths: impl IntoIterator<Item = &'a str>, collapsed: &HashSet<String>) -> Vec<Row> {
    let mut root = Node::default();
    for (i, p) in paths.into_iter().enumerate() {
        let segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
        let Some((name, dirs)) = segs.split_last() else {
            root.files.push((p.to_string(), i));
            root.count += 1;
            continue;
        };
        let mut node = &mut root;
        node.count += 1;
        for d in dirs {
            node = node.dirs.entry(d.to_string()).or_default();
            node.count += 1;
        }
        node.files.push((name.to_string(), i));
    }
    let mut out = Vec::new();
    emit(&root, "", 0, collapsed, &mut out);
    out
}

fn emit(node: &Node, prefix: &str, depth: usize, collapsed: &HashSet<String>, out: &mut Vec<Row>) {
    for (name, child) in &node.dirs {
        let mut label = format!("{name}/");
        let mut path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let mut c = child;
        while c.files.is_empty() && c.dirs.len() == 1 {
            let Some((n, next)) = c.dirs.iter().next() else {
                break;
            };
            label.push_str(n);
            label.push('/');
            path = format!("{path}/{n}");
            c = next;
        }
        let open = !collapsed.contains(&path);
        out.push(Row::Folder {
            path: path.clone(),
            label,
            depth,
            files: c.count,
            open,
        });
        if open {
            emit(c, &path, depth + 1, collapsed, out);
        }
    }
    let mut files: Vec<&(String, usize)> = node.files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(
        files
            .into_iter()
            .map(|&(_, index)| Row::File { index, depth }),
    );
}

/// Every folder path of the tree (for "Collapse all").
pub fn all_folders<'a>(paths: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    rows(paths, &HashSet::new())
        .into_iter()
        .filter_map(|r| match r {
            Row::Folder { path, .. } => Some(path),
            Row::File { .. } => None,
        })
        .collect()
}

/// `path` is inside `folder`.
pub fn is_under(path: &str, folder: &str) -> bool {
    path.len() > folder.len() + 1
        && path.starts_with(folder)
        && path.as_bytes()[folder.len()] == b'/'
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

/// List | Tree switch for the Changes lists.
pub fn toggle(ui: &mut egui::Ui) {
    let mut i = usize::from(tree_mode());
    let r = ui.scope(|ui| mini_segmented(ui, &["List", "Tree"], &mut i));
    if r.inner {
        set_tree_mode(i == 1);
    }
    r.response
        .on_hover_text("List: one flat list · Tree: grouped by folder");
}

/// A small (22 pt) segmented control, for headers. Returns true when the selection changed.
pub fn mini_segmented(ui: &mut egui::Ui, labels: &[&str], selected: &mut usize) -> bool {
    let p = pal(ui);
    let font = FontId::proportional(11.5);
    let painter = ui.painter().clone();
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| {
            painter
                .layout_no_wrap(l.to_string(), font.clone(), p.text)
                .size()
                .x
                + 16.0
        })
        .collect();
    let (rect, _) =
        ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, 22.0), Sense::hover());
    painter.rect_filled(rect, 6.0, p.surface0);
    let mut changed = false;
    let mut x = rect.left() + 2.0;
    for (i, (l, w)) in labels.iter().zip(&widths).enumerate() {
        let seg = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(*w, 18.0));
        let r = ui.interact(seg, ui.scope_id().with(("mini_segment", i)), Sense::click());
        let on = *selected == i;
        if on {
            painter.rect_filled(seg, 4.0, p.surface2);
        } else if r.hovered() {
            painter.rect_filled(seg, 4.0, p.surface1);
        }
        painter.text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            *l,
            font.clone(),
            if on { p.text_strong } else { p.subtext },
        );
        if r.clicked() && !on {
            *selected = i;
            changed = true;
        }
        x += w;
    }
    changed
}

/// Rows for `files`, rebuilt only when the files or the collapsed folders change.
fn cached_rows(
    ui: &egui::Ui,
    key: egui::Id,
    files: &[FileChange],
    collapsed: &HashSet<String>,
) -> Arc<Vec<Row>> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.path.hash(&mut h);
    }
    let mut c: Vec<&String> = collapsed.iter().collect();
    c.sort();
    c.hash(&mut h);
    let hash = h.finish();
    let id = key.with("rows");
    if let Some((old, rows)) = ui.data(|d| d.get_temp::<(u64, Arc<Vec<Row>>)>(id)) {
        if old == hash {
            return rows;
        }
    }
    let rows = Arc::new(rows(files.iter().map(|f| f.path.as_str()), collapsed));
    ui.data_mut(|d| d.insert_temp(id, (hash, rows.clone())));
    rows
}

fn target(staged: bool, path: &str) -> DiffTarget {
    let path = path.to_string();
    if staged {
        DiffTarget::Staged { path }
    } else {
        DiffTarget::Unstaged { path }
    }
}

/// The Staged (`staged`) or Unstaged list as a tree, inside its scroll area. Returns false (and
/// shows nothing) in List mode.
pub fn show(
    ui: &mut egui::Ui,
    tab: &mut RepoTab,
    staged: bool,
    unborn: bool,
    actions: &mut Vec<Action>,
) -> bool {
    if !tree_mode() {
        return false;
    }
    let files = if staged {
        tab.status.staged.clone()
    } else {
        tab.status.unstaged.clone()
    };
    if files.is_empty() {
        ui.label(
            RichText::new(if staged {
                "Nothing staged yet"
            } else {
                "Working copy is clean ✔"
            })
            .weak(),
        );
        return true;
    }
    let sel = views::picked(tab, staged, &files);
    views::picked_bar(ui, tab, staged, &sel, unborn, actions);

    let key = egui::Id::unique(("changes_tree", &tab.path, staged));
    let mut collapsed: HashSet<String> = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    let rows = cached_rows(ui, key, &files, &collapsed);
    // the files in the order they're shown (shift-click ranges, arrow keys)
    let order: Vec<FileChange> = rows
        .iter()
        .filter_map(|r| match r {
            Row::File { index, .. } => files.get(*index).cloned(),
            Row::Folder { .. } => None,
        })
        .collect();
    let row_of_file: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Row::File { .. }))
        .map(|(i, _)| i)
        .collect();

    // ↑ / ↓ move through this list's files (when it holds the shown diff and no text box has
    // the keyboard)
    let current = order
        .iter()
        .position(|f| tab.diff_target.as_ref() == Some(&target(staged, &f.path)));
    let mut scroll_to: Option<usize> = None;
    if let Some(c) = current {
        if ui.memory(|m| m.focused().is_none()) {
            let (up, down) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                )
            });
            let next = if up {
                c.checked_sub(1)
            } else if down {
                (c + 1 < order.len()).then_some(c + 1)
            } else {
                None
            };
            if let Some(n) = next {
                views::file_click(tab, staged, &order, n, egui::Modifiers::NONE);
                scroll_to = row_of_file.get(n).copied();
            }
        }
    }

    let mods = ui.input(|i| i.modifiers);
    let width = ui.available_width();
    let top = ui.cursor().top();
    let clip = ui.clip_rect();
    let n = rows.len();
    let first = (((clip.top() - top) / ROW_H).floor().max(0.0) as usize).min(n);
    let last = ((((clip.bottom() - top) / ROW_H).ceil().max(0.0)) as usize).min(n);
    if let Some(r) = scroll_to {
        let rect = Rect::from_min_size(
            pos2(ui.cursor().left(), top + r as f32 * ROW_H),
            vec2(width, ROW_H),
        );
        ui.scroll_to_rect(rect, None);
    }
    let mut toggle_folder: Option<String> = None;
    let mut set_all: Option<bool> = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if first > 0 {
            ui.allocate_space(vec2(width, first as f32 * ROW_H));
        }
        for row in &rows[first..last.max(first)] {
            let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
            match row {
                Row::Folder {
                    path,
                    label,
                    depth,
                    files: count,
                    open,
                } => {
                    // files below it (conflicted ones are resolved one by one)
                    let inside = || -> Vec<FileChange> {
                        files
                            .iter()
                            .filter(|f| is_under(&f.path, path) && f.kind != ChangeKind::Conflicted)
                            .cloned()
                            .collect()
                    };
                    match folder_row(ui, rect, &resp, staged, label, *depth, *count, *open) {
                        RowClick::Button => {
                            let list = inside();
                            if !list.is_empty() {
                                actions.push(folder_op(staged, unborn, &list));
                            }
                        }
                        RowClick::Discard => {
                            let list = inside();
                            if !list.is_empty() {
                                actions.push(Action::Dialog(discard_folder(path, &list)));
                            }
                        }
                        RowClick::Row => toggle_folder = Some(path.clone()),
                        RowClick::None => {}
                    }
                    resp.context_menu(|ui| {
                        let inside = inside();
                        let n = inside.len();
                        if staged {
                            if ui
                                .add_enabled(
                                    n > 0,
                                    egui::Button::new(format!("Unstage folder ({n})")),
                                )
                                .clicked()
                            {
                                actions.push(folder_op(staged, unborn, &inside));
                                ui.close();
                            }
                        } else {
                            if ui
                                .add_enabled(
                                    n > 0,
                                    egui::Button::new(format!("Stage folder ({n})")),
                                )
                                .clicked()
                            {
                                actions.push(folder_op(staged, unborn, &inside));
                                ui.close();
                            }
                            if ui
                                .add_enabled(n > 0, egui::Button::new("Discard folder…"))
                                .clicked()
                            {
                                actions.push(Action::Dialog(discard_folder(path, &inside)));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Expand all").clicked() {
                            set_all = Some(true);
                            ui.close();
                        }
                        if ui.button("Collapse all").clicked() {
                            set_all = Some(false);
                            ui.close();
                        }
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(format!("{path}/"));
                            ui.close();
                        }
                    });
                }
                Row::File { index, depth } => {
                    let Some(f) = files.get(*index) else { continue };
                    let in_sel = sel.iter().any(|s| s.path == f.path);
                    let selected = in_sel
                        || (sel.is_empty()
                            && tab.diff_target.as_ref() == Some(&target(staged, &f.path)));
                    let click = file_row(ui, rect, &resp, staged, f, *depth, selected);
                    let resp = resp.on_hover_text(&f.path);
                    if click == RowClick::Button || resp.double_clicked() {
                        actions.push(folder_op(staged, unborn, std::slice::from_ref(f)));
                    } else if click == RowClick::Row {
                        if let Some(pos) = order.iter().position(|o| o.path == f.path) {
                            views::file_click(tab, staged, &order, pos, mods);
                        }
                    }
                    resp.context_menu(|ui| {
                        views::file_menu(ui, tab, f, &sel, in_sel, staged, unborn, actions)
                    });
                }
            }
        }
        if last < n {
            ui.allocate_space(vec2(width, (n - last) as f32 * ROW_H));
        }
    });

    if let Some(p) = toggle_folder {
        if !collapsed.remove(&p) {
            collapsed.insert(p);
        }
    }
    match set_all {
        Some(true) => collapsed.clear(),
        Some(false) => collapsed = all_folders(files.iter().map(|f| f.path.as_str())),
        None => {}
    }
    ui.data_mut(|d| d.insert_temp(key, collapsed));
    true
}

/// Stage (unstaged list) or unstage (staged list) these files.
fn folder_op(staged: bool, unborn: bool, files: &[FileChange]) -> Action {
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    if staged {
        Action::Run(Op::Unstage { paths, unborn })
    } else {
        Action::Run(Op::Stage(paths))
    }
}

fn discard_folder(folder: &str, files: &[FileChange]) -> Dialog {
    let (tracked, untracked) = views::split_tracked(files);
    Dialog::Confirm {
        title: "Discard changes".into(),
        text: format!(
            "Discard the changes in {} file(s) in '{folder}/'?{}\nThis cannot be undone.",
            files.len(),
            if untracked.is_empty() {
                String::new()
            } else {
                format!("\n{} untracked file(s) will be deleted.", untracked.len())
            }
        ),
        op: Op::Discard { tracked, untracked },
        danger: true,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowClick {
    None,
    /// The row itself.
    Row,
    /// Its stage / unstage button.
    Button,
    /// Its Discard button (folders).
    Discard,
}

/// Row background + the stage / unstage button on the left.
fn row_base(
    ui: &mut egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    staged: bool,
    selected: bool,
) -> bool {
    let p = pal(ui);
    if selected {
        ui.painter().rect_filled(rect, 5.0, p.selection);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, p.hover);
    }
    let b = Rect::from_min_size(
        pos2(rect.left() + 2.0, rect.top() + 2.0),
        vec2(22.0, ROW_H - 4.0),
    );
    let (icon, tip) = if staged {
        ("−", "Unstage")
    } else {
        ("+", "Stage")
    };
    ui.place(b, egui::Button::new(icon).small())
        .on_hover_text(tip)
        .clicked()
}

#[allow(clippy::too_many_arguments)]
fn folder_row(
    ui: &mut egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    staged: bool,
    label: &str,
    depth: usize,
    count: usize,
    open: bool,
) -> RowClick {
    let mut click = RowClick::None;
    if row_base(ui, rect, resp, staged, false) {
        click = RowClick::Button;
    }
    let p = pal(ui);
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    let x = rect.left() + 30.0 + depth as f32 * INDENT;
    theme::paint_caret(
        &painter,
        pos2(x + 4.0, cy),
        open,
        if resp.hovered() { p.text } else { p.faint },
    );
    painter.text(
        pos2(x + 20.0, cy),
        egui::Align2::CENTER_CENTER,
        if open { "🗁" } else { "🗀" },
        FontId::proportional(12.5),
        p.yellow,
    );
    // right: count pill (+ Discard on hover in the Unstaged list)
    let mut right = rect.right() - 6.0;
    let t = count.to_string();
    let w = theme::pill_width(&painter, &t);
    theme::paint_pill(&painter, right - w, cy, &t, p.surface1, p.subtext);
    right -= w + 6.0;
    if !staged && ui.rect_contains_pointer(rect) {
        let g = painter.layout_no_wrap("Discard…".into(), FontId::proportional(11.5), p.text);
        let bw = g.size().x + 12.0;
        let b = Rect::from_min_max(
            pos2(right - bw, rect.top() + 3.0),
            pos2(right, rect.bottom() - 3.0),
        );
        if ui
            .place(
                b,
                egui::Button::new(RichText::new("Discard…").size(11.5)).small(),
            )
            .on_hover_text("Discard every change in this folder")
            .clicked()
        {
            click = RowClick::Discard;
        }
        right -= bw + 6.0;
    }
    clipped_label(ui, rect, x + 31.0, right, label, p.text);
    if click == RowClick::None && resp.clicked() {
        click = RowClick::Row;
    }
    click
}

fn file_row(
    ui: &mut egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    staged: bool,
    f: &FileChange,
    depth: usize,
    selected: bool,
) -> RowClick {
    let mut click = RowClick::None;
    if row_base(ui, rect, resp, staged, selected) {
        click = RowClick::Button;
    }
    let p = pal(ui);
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    // files line up under their folder's icon
    let x = rect.left() + 30.0 + depth as f32 * INDENT + 11.0;
    let kc = views::kind_color(p, f.kind);
    let br = Rect::from_center_size(pos2(x + 9.0, cy), vec2(18.0, 18.0));
    painter.rect_filled(br, 5.0, theme::alpha(kc, 0.16));
    painter.text(
        br.center(),
        egui::Align2::CENTER_CENTER,
        f.kind.letter(),
        FontId::monospace(11.0),
        kc,
    );
    let name = f
        .path
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(&f.path);
    let color = if selected { p.sel_text } else { p.text };
    clipped_label(ui, rect, x + 24.0, rect.right() - 6.0, name, color);
    if click == RowClick::None && resp.clicked() {
        click = RowClick::Row;
    }
    click
}

/// A one-line label from `x` to `right`, cut off at the edge.
fn clipped_label(ui: &egui::Ui, rect: Rect, x: f32, right: f32, text: &str, color: Color32) {
    let painter = ui.painter();
    let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(13.0), color);
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right.max(x), rect.bottom()))
        .intersect(ui.clip_rect());
    let gh = g.size().y;
    painter
        .with_clip_rect(clip)
        .galley(pos2(x, rect.center().y - gh / 2.0), g, color);
}

/// Dev only (`FOXGIT_DEMO=tree`): the Changes lists as trees.
#[cfg(debug_assertions)]
pub fn demo(k: &str) -> bool {
    if k == "tree" {
        set_tree_mode(true);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(rows: &[Row], paths: &[&str]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Folder {
                    label,
                    depth,
                    files,
                    open,
                    ..
                } => format!(
                    "{}{}{label} ({files})",
                    "  ".repeat(*depth),
                    if *open { "▾" } else { "▸" }
                ),
                Row::File { index, depth } => {
                    format!(
                        "{}{}",
                        "  ".repeat(*depth),
                        paths[*index].rsplit('/').next().unwrap()
                    )
                }
            })
            .collect()
    }

    const PATHS: &[&str] = &[
        "README.md",
        "src/app/commands.rs",
        "src/app/settings.rs",
        "src/main.rs",
        "docs/notes/a/b.md",
        "assets/icon/fox.png",
        "assets/logo.png",
    ];

    #[test]
    fn folders_first_with_counts_and_compacted_chains() {
        let rows = rows(PATHS.iter().copied(), &HashSet::new());
        assert_eq!(
            labels(&rows, PATHS),
            [
                "▾assets/ (2)",
                "  ▾icon/ (1)",
                "    fox.png",
                "  logo.png",
                "▾docs/notes/a/ (1)",
                "  b.md",
                "▾src/ (3)",
                "  ▾app/ (2)",
                "    commands.rs",
                "    settings.rs",
                "  main.rs",
                "README.md",
            ]
        );
        match &rows[4] {
            Row::Folder { path, .. } => assert_eq!(path, "docs/notes/a"),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn collapsed_folders_hide_their_contents() {
        let collapsed: HashSet<String> = ["src".to_string(), "docs/notes/a".to_string()].into();
        let rows = rows(PATHS.iter().copied(), &collapsed);
        assert_eq!(
            labels(&rows, PATHS),
            [
                "▾assets/ (2)",
                "  ▾icon/ (1)",
                "    fox.png",
                "  logo.png",
                "▸docs/notes/a/ (1)",
                "▸src/ (3)",
                "README.md",
            ]
        );
        assert_eq!(
            all_folders(PATHS.iter().copied()),
            ["assets", "assets/icon", "docs/notes/a", "src", "src/app"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        );
    }

    #[test]
    fn file_indices_point_back_into_the_input() {
        let paths = ["b/x.txt", "a.txt", "b/c/y.txt"];
        let rows = rows(paths.iter().copied(), &HashSet::new());
        let files: Vec<usize> = rows
            .iter()
            .filter_map(|r| match r {
                Row::File { index, .. } => Some(*index),
                _ => None,
            })
            .collect();
        // b/ (c/ y.txt, x.txt), then a.txt
        assert_eq!(files, [2, 0, 1]);
        assert!(super::rows(std::iter::empty(), &HashSet::new()).is_empty());
    }

    #[test]
    fn under_a_folder() {
        assert!(is_under("src/app/x.rs", "src/app"));
        assert!(is_under("src/app/x.rs", "src"));
        assert!(!is_under("src/apples.rs", "src/app"));
        assert!(!is_under("src/app", "src/app"));
        assert!(is_under("ไทย dir/ไฟล์.txt", "ไทย dir"));
    }
}
