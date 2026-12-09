//! The ClickUp List view, painted like ClickUp's own: tasks grouped (by status by default —
//! or priority, List, assignee, none) under coloured group headers, aligned columns (Name ·
//! Assignee · Due date · Priority · List), avatars, flags and tag chips. Every row — group
//! headers too — has one height, so the list stays virtualized: `flatten` turns the groups into
//! `[Header | Task]` rows for `ScrollArea::show_rows`.
//!
//! Pure (unit-tested in tests.rs): `group_tasks` (status order: kind open → custom → done →
//! closed, then `Status::order`), `nest` (subtasks right under their parent when both are in the
//! group), `shared_prefix` / `strip_prefix` (a "[Prefix]" every task of a group shares is shown
//! once in its header), `due_label`, `flatten`, `subtask_counts`, `columns` (what fits a width).
//! The painters take their colours from `theme::pal`; ClickUp's own colours (statuses, tags,
//! people) fill pills with a text colour that reads on them (`on_fill`).

use super::watch::AlertKind;
use super::{Assignee, ChatState, InChat, Status, Tag, Task};
use crate::theme::{self, Palette};
use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, FontId, Galley, Rect, Sense, Stroke};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Every row of the list, group headers too (uniform: the list is virtualized).
pub const ROW_H: f32 = 36.0;
/// Home's compact rows.
pub const COMPACT_H: f32 = 30.0;
/// The checkbox column.
pub const CHECK_W: f32 = 34.0;
/// The status ring before the key.
const STATUS_W: f32 = 20.0;
/// Indent per subtask level.
const INDENT: f32 = 18.0;
/// Deeper subtasks stay at this indent.
pub const MAX_DEPTH: u8 = 3;

// ---------------------------------------------------------------------------
// Grouping (pure)
// ---------------------------------------------------------------------------

/// What the list is grouped by (saved as `key()` in `Config::group_by`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GroupBy {
    #[default]
    Status,
    Priority,
    List,
    Assignee,
    None,
}

impl GroupBy {
    pub const ALL: [GroupBy; 5] = [
        GroupBy::Status,
        GroupBy::Priority,
        GroupBy::List,
        GroupBy::Assignee,
        GroupBy::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GroupBy::Status => "Status",
            GroupBy::Priority => "Priority",
            GroupBy::List => "List",
            GroupBy::Assignee => "Assignee",
            GroupBy::None => "None",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            GroupBy::Status => "status",
            GroupBy::Priority => "priority",
            GroupBy::List => "list",
            GroupBy::Assignee => "assignee",
            GroupBy::None => "none",
        }
    }

    /// Unknown / empty → by status.
    pub fn from_key(k: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|g| g.key() == k)
            .unwrap_or_default()
    }
}

/// How a group header is painted.
#[derive(Clone, Debug, PartialEq)]
pub enum Tone {
    /// A status pill in ClickUp's colour ("#4194f6").
    Status(String),
    /// A priority pill (1 urgent … 4 low, 0 none).
    Priority(u8),
    /// An assignee: their avatar and name.
    Person(Assignee),
    /// A List, "Unassigned", everything.
    Plain,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Stable within its grouping ("status:in progress", "priority:2", "list:<id>", "user:<id>").
    pub key: String,
    pub label: String,
    pub tone: Tone,
    /// Done / closed statuses: the group starts folded.
    pub finished: bool,
    /// (task index, depth) in display order: subtasks right under their parent.
    pub rows: Vec<(usize, u8)>,
    /// A leading "[Prefix]" every task of the group shares (shown once, in the header).
    pub prefix: Option<String>,
}

impl Group {
    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

/// open → custom → done → closed (ClickUp's own order of status kinds).
pub fn kind_rank(kind: &str) -> u8 {
    match kind {
        "open" => 0,
        "done" => 2,
        "closed" => 3,
        _ => 1,
    }
}

pub fn priority_name(n: u8) -> &'static str {
    match n {
        1 => "Urgent",
        2 => "High",
        3 => "Normal",
        4 => "Low",
        _ => "No priority",
    }
}

/// The groups of `tasks` (in load order inside a group, subtasks under their parent). Statuses
/// are matched by name across Lists and ordered by kind, then `Status::order`; priorities urgent
/// → low → none; Lists and people by name (`me` first, "Unassigned" last). By assignee, a task
/// with several people is in each of their groups. `None` = one group of everything.
pub fn group_tasks(tasks: &[Task], by: GroupBy, me: Option<&str>) -> Vec<Group> {
    type Sort = (u8, i64, String);
    struct G {
        sort: Sort,
        group: Group,
        members: Vec<usize>,
    }
    let mut gs: Vec<G> = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        let entries: Vec<(String, String, Tone, bool, Sort)> = match by {
            GroupBy::Status => {
                let name = if t.status.name.trim().is_empty() {
                    "no status".to_string()
                } else {
                    t.status.name.clone()
                };
                let low = name.to_lowercase();
                vec![(
                    format!("status:{low}"),
                    name,
                    Tone::Status(t.status.color.clone()),
                    t.status.finished(),
                    (kind_rank(&t.status.kind), t.status.order, low),
                )]
            }
            GroupBy::Priority => {
                let n = if (1..=4).contains(&t.priority) {
                    t.priority
                } else {
                    0
                };
                vec![(
                    format!("priority:{n}"),
                    priority_name(n).to_string(),
                    Tone::Priority(n),
                    false,
                    (if n == 0 { 9 } else { n }, 0, String::new()),
                )]
            }
            GroupBy::List => {
                let name = if t.list.name.is_empty() {
                    "No list".to_string()
                } else {
                    t.list.name.clone()
                };
                let low = name.to_lowercase();
                vec![(
                    format!("list:{}", t.list.id),
                    name,
                    Tone::Plain,
                    false,
                    (0, 0, low),
                )]
            }
            GroupBy::Assignee if t.assignees.is_empty() => vec![(
                "user:".into(),
                "Unassigned".into(),
                Tone::Plain,
                false,
                (2, 0, String::new()),
            )],
            GroupBy::Assignee => t
                .assignees
                .iter()
                .map(|a| {
                    let mine = me.is_some_and(|m| m.eq_ignore_ascii_case(&a.name));
                    (
                        format!("user:{}", a.key()),
                        a.name.clone(),
                        Tone::Person(a.clone()),
                        false,
                        (u8::from(!mine), 0, a.name.to_lowercase()),
                    )
                })
                .collect(),
            GroupBy::None => vec![(
                "all".into(),
                String::new(),
                Tone::Plain,
                false,
                (0, 0, String::new()),
            )],
        };
        for (key, label, tone, finished, sort) in entries {
            match gs.iter_mut().find(|g| g.group.key == key) {
                Some(g) => {
                    if !g.members.contains(&i) {
                        g.members.push(i);
                    }
                    if sort < g.sort {
                        g.sort = sort;
                    }
                }
                None => gs.push(G {
                    sort,
                    group: Group {
                        key,
                        label,
                        tone,
                        finished,
                        rows: Vec::new(),
                        prefix: None,
                    },
                    members: vec![i],
                }),
            }
        }
    }
    gs.sort_by(|a, b| a.sort.cmp(&b.sort));
    gs.into_iter()
        .map(|g| {
            let mut group = g.group;
            group.rows = nest(tasks, &g.members);
            if by != GroupBy::None {
                group.prefix = shared_prefix(g.members.iter().map(|&i| tasks[i].name.as_str()));
            }
            group
        })
        .collect()
}

/// `members` (task indices, in order) with each subtask right under its parent when the parent
/// is a member too, one level deeper (≤ `MAX_DEPTH`). Others keep their place at the top level.
pub fn nest(tasks: &[Task], members: &[usize]) -> Vec<(usize, u8)> {
    let ids: HashSet<&str> = members.iter().map(|&i| tasks[i].id.as_str()).collect();
    let parent_of = |i: usize| {
        tasks[i]
            .parent
            .as_deref()
            .filter(|p| *p != tasks[i].id && ids.contains(p))
    };
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for &i in members {
        if let Some(p) = parent_of(i) {
            children.entry(p).or_default().push(i);
        }
    }
    fn walk(
        tasks: &[Task],
        children: &HashMap<&str, Vec<usize>>,
        i: usize,
        depth: u8,
        done: &mut HashSet<usize>,
        out: &mut Vec<(usize, u8)>,
    ) {
        if !done.insert(i) {
            return;
        }
        out.push((i, depth));
        if let Some(kids) = children.get(tasks[i].id.as_str()) {
            for &c in kids {
                walk(tasks, children, c, (depth + 1).min(MAX_DEPTH), done, out);
            }
        }
    }
    let mut out = Vec::with_capacity(members.len());
    let mut done = HashSet::new();
    for &i in members {
        if parent_of(i).is_none() {
            walk(tasks, &children, i, 0, &mut done, &mut out);
        }
    }
    // a parent loop (shouldn't happen): what's left goes to the top level
    for &i in members {
        walk(tasks, &children, i, 0, &mut done, &mut out);
    }
    out
}

/// A leading "[Something]" of a task name (≤ 40 characters inside).
pub fn bracket_prefix(name: &str) -> Option<&str> {
    let s = name.trim_start();
    if !s.starts_with('[') {
        return None;
    }
    let end = s.find(']')?;
    let inner = s[1..end].trim();
    if inner.is_empty() || inner.chars().count() > 40 {
        return None;
    }
    Some(&s[..=end])
}

/// `name` without a leading `prefix` (and the separator after it); the name itself when it
/// doesn't start with it or nothing would be left.
pub fn strip_prefix<'a>(name: &'a str, prefix: &str) -> &'a str {
    name.trim_start()
        .strip_prefix(prefix)
        .map(|r| r.trim_start_matches(|c: char| c.is_whitespace() || "-–—:|·".contains(c)))
        .filter(|r| !r.is_empty())
        .unwrap_or(name)
}

/// The "[Prefix]" every one of `names` (two or more) starts with, when stripping it leaves
/// something of each.
pub fn shared_prefix<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut it = names.into_iter();
    let first = it.next()?;
    let prefix = bracket_prefix(first)?;
    let keeps = |n: &str| strip_prefix(n, prefix).len() < n.len();
    if !keeps(first) {
        return None;
    }
    let mut count = 1;
    for n in it {
        if bracket_prefix(n) != Some(prefix) || !keeps(n) {
            return None;
        }
        count += 1;
    }
    (count >= 2).then(|| prefix.to_string())
}

/// One line of the virtualized list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Header(usize),
    Task {
        group: usize,
        task: usize,
        depth: u8,
    },
}

/// The groups as rows: a header each (when `headers`), then its tasks unless `folded`.
pub fn flatten(groups: &[Group], headers: bool, folded: impl Fn(&Group) -> bool) -> Vec<Row> {
    let mut out = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        if headers {
            out.push(Row::Header(gi));
            if folded(g) {
                continue;
            }
        }
        out.extend(g.rows.iter().map(|&(task, depth)| Row::Task {
            group: gi,
            task,
            depth,
        }));
    }
    out
}

/// Task id → how many of `tasks` are its subtasks.
pub fn subtask_counts(tasks: &[Task]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for t in tasks {
        if let Some(p) = t.parent.as_deref().filter(|p| !p.is_empty() && *p != t.id) {
            *m.entry(p.to_string()).or_insert(0) += 1;
        }
    }
    m
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    Overdue,
    Today,
    Later,
}

/// "today" / "tomorrow" / "yesterday" / "Dec 11" ("Dec 11, 2027" in another year).
pub fn due_label(due: chrono::NaiveDate, today: chrono::NaiveDate) -> (String, Due) {
    use chrono::Datelike;
    let days = (due - today).num_days();
    let date = if due.year() == today.year() {
        due.format("%b %-d").to_string()
    } else {
        due.format("%b %-d, %Y").to_string()
    };
    match days {
        0 => ("today".into(), Due::Today),
        1 => ("tomorrow".into(), Due::Later),
        -1 => ("yesterday".into(), Due::Overdue),
        d if d < 0 => (date, Due::Overdue),
        _ => (date, Due::Later),
    }
}

/// `due_label` of a ClickUp due date (unix ms) in local time.
pub fn due_of(ms: i64) -> Option<(String, Due)> {
    use chrono::TimeZone;
    let d = chrono::Local
        .timestamp_millis_opt(ms)
        .single()?
        .date_naive();
    Some(due_label(d, chrono::Local::now().date_naive()))
}

// ---------------------------------------------------------------------------
// Columns (pure)
// ---------------------------------------------------------------------------

/// The name keeps at least this much before columns give way.
pub const NAME_MIN: f32 = 300.0;
const ASSIGNEE_NAMES: f32 = 136.0;
const ASSIGNEE_AVATARS: f32 = 76.0;
const DUE_W: f32 = 92.0;
const PRIO_LABEL: f32 = 92.0;
const PRIO_FLAG: f32 = 40.0;
const LIST_W: f32 = 140.0;
const RIGHT_PAD: f32 = 8.0;

/// The right-hand columns' widths (0 = not shown).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cols {
    pub assignee: f32,
    /// Names next to the avatars.
    pub names: bool,
    pub due: f32,
    pub priority: f32,
    /// "High" next to the flag.
    pub prio_label: bool,
    pub list: f32,
}

/// Left edges of the columns in a row ending at `right`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColX {
    pub name_right: f32,
    pub assignee: f32,
    pub due: f32,
    pub priority: f32,
    pub list: f32,
}

impl Cols {
    pub fn width(&self) -> f32 {
        self.assignee + self.due + self.priority + self.list + RIGHT_PAD
    }

    pub fn xs(&self, right: f32) -> ColX {
        let list = right - RIGHT_PAD - self.list;
        let priority = list - self.priority;
        let due = priority - self.due;
        let assignee = due - self.assignee;
        ColX {
            name_right: assignee - 10.0,
            assignee,
            due,
            priority,
            list,
        }
    }
}

/// What fits a row `width` wide whose name starts `lead` in: everything, then (narrower) no
/// List column, then the priority flag without its label, then avatars without names.
pub fn columns(width: f32, lead: f32, with_list: bool) -> Cols {
    let mut c = Cols {
        assignee: ASSIGNEE_NAMES,
        names: true,
        due: DUE_W,
        priority: PRIO_LABEL,
        prio_label: true,
        list: if with_list { LIST_W } else { 0.0 },
    };
    let fits = |c: &Cols| width - lead - c.width() >= NAME_MIN;
    if !fits(&c) {
        c.list = 0.0;
    }
    if !fits(&c) {
        c.priority = PRIO_FLAG;
        c.prio_label = false;
    }
    if !fits(&c) {
        c.assignee = ASSIGNEE_AVATARS;
        c.names = false;
    }
    c
}

/// Where the name starts: checkbox, status ring, key column.
pub fn lead(key_w: f32) -> f32 {
    CHECK_W + STATUS_W + key_w + 8.0
}

// ---------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------

pub(super) fn hex(c: &str) -> Option<Color32> {
    let c = c.trim().strip_prefix('#')?;
    let c = if c.len() == 3 {
        c.chars().flat_map(|x| [x, x]).collect::<String>()
    } else {
        c.to_string()
    };
    if c.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(&c, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn lum(c: Color32) -> f32 {
    (0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32) / 255.0
}

/// Text on a `fill`: near-black on light colours, white on the rest (like ClickUp's pills).
pub fn on_fill(fill: Color32) -> Color32 {
    if lum(fill) > 0.65 {
        Color32::from_rgb(28, 30, 36)
    } else {
        Color32::WHITE
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// A colour used as text / a thin mark on this theme (ClickUp's light greys vanish on white).
pub(super) fn readable(c: Color32, p: &Palette) -> Color32 {
    let l = lum(c);
    if !p.dark && l > 0.62 {
        Color32::from_rgb(
            (c.r() as f32 * 0.55) as u8,
            (c.g() as f32 * 0.55) as u8,
            (c.b() as f32 * 0.55) as u8,
        )
    } else if p.dark && l < 0.3 {
        p.subtext
    } else {
        c
    }
}

pub(super) fn status_color(s: &Status, p: &Palette) -> Color32 {
    readable(hex(&s.color).unwrap_or(p.subtext), p)
}

/// urgent red, high yellow, normal blue, low grey.
pub(super) fn priority_color(n: u8, p: &Palette) -> Color32 {
    match n {
        1 => p.red,
        2 => p.yellow,
        3 => p.blue,
        _ => p.faint,
    }
}

fn avatar_fill(color: &str, name: &str) -> Color32 {
    hex(color).unwrap_or_else(|| theme::name_color(name))
}

// ---------------------------------------------------------------------------
// Painters
// ---------------------------------------------------------------------------

/// One line of text, cut with "…" at `max_w`.
fn one_line(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(8.0));
    painter.layout_job(job)
}

/// Small caps-ish label: upper case, a little letter spacing.
fn caps(painter: &egui::Painter, text: &str, size: f32, color: Color32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            extra_letter_spacing: 0.6,
            ..Default::default()
        },
    );
    painter.layout_job(job)
}

/// A painted checkbox; `order` = its number in tick order (shown instead of the check mark).
pub(super) fn paint_check(
    painter: &egui::Painter,
    c: egui::Pos2,
    on: bool,
    partly: bool,
    order: Option<usize>,
    p: &Palette,
) {
    let r = Rect::from_center_size(c, vec2(15.0, 15.0));
    if on {
        painter.rect_filled(r, 3.5, p.accent);
        match order {
            Some(n) => {
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    n.to_string(),
                    FontId::proportional(10.0),
                    p.on_accent,
                );
            }
            None => {
                let s = Stroke::new(1.8, p.on_accent);
                painter.line_segment([pos2(c.x - 4.0, c.y + 0.2), pos2(c.x - 1.2, c.y + 3.0)], s);
                painter.line_segment([pos2(c.x - 1.2, c.y + 3.0), pos2(c.x + 4.2, c.y - 3.2)], s);
            }
        }
    } else {
        painter.rect_stroke(
            r,
            3.5,
            Stroke::new(1.3, p.border_strong),
            egui::StrokeKind::Inside,
        );
        if partly {
            painter.line_segment(
                [pos2(c.x - 3.5, c.y), pos2(c.x + 3.5, c.y)],
                Stroke::new(1.8, p.accent),
            );
        }
    }
}

/// The status mark before a task: a ring (open), a ring with a dot (in progress / custom), a
/// filled circle with a check (done / closed) — in the status's colour.
pub fn paint_status_icon(painter: &egui::Painter, c: egui::Pos2, s: &Status, p: &Palette) {
    let col = status_color(s, p);
    let r = 5.5;
    if s.finished() {
        painter.circle_filled(c, r + 0.8, col);
        let st = Stroke::new(1.5, on_fill(col));
        painter.line_segment([pos2(c.x - 2.6, c.y + 0.1), pos2(c.x - 0.6, c.y + 2.1)], st);
        painter.line_segment([pos2(c.x - 0.6, c.y + 2.1), pos2(c.x + 2.8, c.y - 2.0)], st);
    } else {
        painter.circle_stroke(c, r, Stroke::new(1.7, col));
        if s.kind != "open" && !s.kind.is_empty() {
            painter.circle_filled(c, 2.4, col);
        }
    }
}

/// A priority flag (pole + pennant), its pole at `x`, centred on `cy`. Width ≈ 10.
pub fn paint_flag(painter: &egui::Painter, x: f32, cy: f32, color: Color32) {
    let top = cy - 6.5;
    painter.line_segment(
        [pos2(x, top - 0.5), pos2(x, cy + 7.0)],
        Stroke::new(1.6, color),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            pos2(x + 0.5, top),
            pos2(x + 10.0, top + 1.2),
            pos2(x + 10.0, top + 6.8),
            pos2(x + 0.5, top + 7.5),
        ],
        color,
        Stroke::NONE,
    ));
}

/// A round avatar with initials; `ring` = the colour around it (separates overlapping ones).
pub fn paint_avatar(
    painter: &egui::Painter,
    c: egui::Pos2,
    r: f32,
    name: &str,
    initials: &str,
    color: &str,
    ring: Color32,
) {
    let fill = avatar_fill(color, name);
    painter.circle_filled(c, r + 1.5, ring);
    painter.circle_filled(c, r, fill);
    let text = if initials.trim().is_empty() {
        super::initials_of(name)
    } else {
        initials.to_string()
    };
    let size = if text.chars().count() > 1 {
        r * 0.82
    } else {
        r * 1.0
    };
    painter.text(
        c,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(size),
        on_fill(fill),
    );
}

/// Overlapping avatars from `at` (left edge, centre line; ≤ `max`, the last one "+n").
/// Returns the width used.
pub fn paint_avatars(
    painter: &egui::Painter,
    at: egui::Pos2,
    people: &[Assignee],
    max: usize,
    r: f32,
    ring: Color32,
    p: &Palette,
) -> f32 {
    if people.is_empty() {
        return 0.0;
    }
    let max = max.max(1);
    let shown = if people.len() > max {
        max - 1
    } else {
        people.len()
    };
    let (left, cy) = (at.x, at.y);
    let step = r * 1.75;
    let mut n = 0;
    for a in people.iter().take(shown) {
        let c = pos2(left + r + n as f32 * step, cy);
        paint_avatar(painter, c, r, &a.name, &a.initials(), &a.color, ring);
        n += 1;
    }
    if people.len() > shown {
        let c = pos2(left + r + n as f32 * step, cy);
        painter.circle_filled(c, r + 1.5, ring);
        painter.circle_filled(c, r, p.surface2);
        painter.text(
            c,
            Align2::CENTER_CENTER,
            format!("+{}", people.len() - shown),
            FontId::proportional(r * 0.85),
            p.text,
        );
        n += 1;
    }
    r * 2.0 + (n.max(1) - 1) as f32 * step
}

/// A tag's fill and text: ClickUp's background, with its text colour when that reads on it.
fn tag_colors(t: &Tag, p: &Palette) -> (Color32, Color32) {
    match (hex(&t.bg), hex(&t.fg)) {
        (Some(bg), Some(fg)) if (lum(bg) - lum(fg)).abs() > 0.45 => (bg, fg),
        (Some(bg), _) => (bg, on_fill(bg)),
        (None, Some(fg)) => (theme::alpha(fg, 0.2), readable(fg, p)),
        _ => (p.surface2, p.subtext),
    }
}

/// A tag chip from `left`; returns its width.
fn paint_tag(painter: &egui::Painter, left: f32, cy: f32, t: &Tag, p: &Palette) -> f32 {
    let (fill, fg) = tag_colors(t, p);
    let g = one_line(painter, &t.name, FontId::proportional(10.5), fg, 120.0);
    let w = g.size().x + 12.0;
    let r = Rect::from_min_size(pos2(left, cy - 8.5), vec2(w, 17.0));
    painter.rect_filled(r, 4.0, fill);
    painter.galley(pos2(left + 6.0, cy - g.size().y / 2.0), g, fg);
    w
}

fn tag_width(painter: &egui::Painter, t: &Tag) -> f32 {
    one_line(
        painter,
        &t.name,
        FontId::proportional(10.5),
        Color32::WHITE,
        120.0,
    )
    .size()
    .x + 12.0
}

/// A rounded upper-case label pill (22 px) from `left`; returns its width.
fn paint_pill(
    painter: &egui::Painter,
    left: f32,
    cy: f32,
    text: &str,
    fill: Color32,
    fg: Color32,
) -> f32 {
    let g = caps(painter, text, 11.0, fg);
    let w = g.size().x + 16.0;
    let r = Rect::from_min_size(pos2(left, cy - 11.0), vec2(w, 22.0));
    painter.rect_filled(r, 5.0, fill);
    painter.galley(pos2(left + 8.0, cy - g.size().y / 2.0), g, fg);
    w
}

/// "↳ 3": a painted hook and the number of subtasks. Returns its width.
fn paint_subtasks(painter: &egui::Painter, left: f32, cy: f32, n: usize, p: &Palette) -> f32 {
    let g = painter.layout_no_wrap(n.to_string(), FontId::proportional(11.0), p.subtext);
    let w = 22.0 + g.size().x;
    let r = Rect::from_min_size(pos2(left, cy - 8.5), vec2(w, 17.0));
    painter.rect_stroke(
        r,
        4.0,
        Stroke::new(1.0, p.border_strong),
        egui::StrokeKind::Inside,
    );
    let s = Stroke::new(1.3, p.subtext);
    let x = left + 7.0;
    painter.line_segment([pos2(x, cy - 4.5), pos2(x, cy + 1.5)], s);
    painter.line_segment([pos2(x, cy + 1.5), pos2(x + 6.5, cy + 1.5)], s);
    painter.line_segment([pos2(x + 4.0, cy - 1.0), pos2(x + 6.8, cy + 1.5)], s);
    painter.line_segment([pos2(x + 4.0, cy + 4.0), pos2(x + 6.8, cy + 1.5)], s);
    painter.galley(pos2(left + 16.0, cy - g.size().y / 2.0), g, p.subtext);
    w
}

/// The column names above the list (they line up with `task_row`'s columns).
pub fn column_header(ui: &mut egui::Ui, cols: &Cols) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let cy = rect.center().y;
    let xs = cols.xs(rect.right());
    let label = |x: f32, s: &str| {
        let g = caps(&painter, s, 10.0, p.faint);
        painter.galley(pos2(x, cy - g.size().y / 2.0), g, p.faint);
    };
    label(rect.left() + CHECK_W + 2.0, "Name");
    label(xs.assignee + 4.0, "Assignee");
    label(xs.due + 4.0, "Due date");
    if cols.prio_label {
        label(xs.priority + 4.0, "Priority");
    } else {
        paint_flag(&painter, xs.priority + 8.0, cy, p.faint);
    }
    if cols.list > 0.0 {
        label(xs.list + 4.0, "List");
    }
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border),
    );
}

/// The label of a group header from `left` (pill, avatar + name …); returns its width.
fn paint_group_label(painter: &egui::Painter, left: f32, cy: f32, g: &Group, p: &Palette) -> f32 {
    match &g.tone {
        Tone::Status(c) => {
            let fill = hex(c).unwrap_or(p.surface2);
            paint_pill(painter, left, cy, &g.label, fill, on_fill(fill))
        }
        Tone::Priority(n) if (1..=4).contains(n) => {
            let fill = priority_color(*n, p);
            let fg = on_fill(fill);
            let g2 = caps(painter, &g.label, 11.0, fg);
            let w = g2.size().x + 34.0;
            let r = Rect::from_min_size(pos2(left, cy - 11.0), vec2(w, 22.0));
            painter.rect_filled(r, 5.0, fill);
            paint_flag(painter, left + 9.0, cy, fg);
            painter.galley(pos2(left + 26.0, cy - g2.size().y / 2.0), g2, fg);
            w
        }
        Tone::Priority(_) | Tone::Plain => {
            paint_pill(painter, left, cy, &g.label, p.surface1, p.text_strong)
        }
        Tone::Person(a) => {
            paint_avatar(
                painter,
                pos2(left + 11.0, cy),
                11.0,
                &a.name,
                &a.initials(),
                &a.color,
                p.base,
            );
            let t =
                painter.layout_no_wrap(a.name.clone(), FontId::proportional(13.5), p.text_strong);
            let w = t.size().x;
            painter.galley(pos2(left + 28.0, cy - t.size().y / 2.0), t, p.text_strong);
            28.0 + w
        }
    }
}

/// A group header: tick-all box, caret, the group's pill, its count and shared "[Prefix]".
/// Returns the header's response (click = fold / unfold) and its checkbox's.
pub fn header_row(
    ui: &mut egui::Ui,
    g: &Group,
    folded: bool,
    all_ticked: bool,
    some_ticked: bool,
    id: egui::Id,
) -> (egui::Response, egui::Response) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let row = ui.interact(rect, id.with("head"), Sense::click());
    let check = ui.interact(
        Rect::from_min_size(rect.min, vec2(CHECK_W, ROW_H)),
        id.with("head_check"),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        // a little lower than the middle: room between groups
        let cy = rect.center().y + 3.0;
        let hot = row.hovered() && !check.hovered();
        paint_check(
            &painter,
            pos2(rect.left() + 17.0, cy),
            all_ticked,
            some_ticked && !all_ticked,
            None,
            p,
        );
        theme::paint_caret(
            &painter,
            pos2(rect.left() + CHECK_W + 5.0, cy),
            !folded,
            if hot { p.text_strong } else { p.subtext },
        );
        let mut x = rect.left() + CHECK_W + 16.0;
        x += paint_group_label(&painter, x, cy, g, p) + 10.0;
        let n =
            painter.layout_no_wrap(g.count().to_string(), FontId::proportional(12.5), p.subtext);
        let nw = n.size().x;
        painter.galley(pos2(x, cy - n.size().y / 2.0), n, p.subtext);
        x += nw + 12.0;
        if let Some(pf) = &g.prefix {
            let inner = pf.trim_start_matches('[').trim_end_matches(']').trim();
            let t = one_line(
                &painter,
                inner,
                FontId::proportional(11.0),
                p.subtext,
                (rect.right() - x - 20.0).max(40.0),
            );
            let w = t.size().x + 14.0;
            let r = Rect::from_min_size(pos2(x, cy - 9.0), vec2(w, 18.0));
            painter.rect_stroke(
                r,
                9.0,
                Stroke::new(1.0, p.border_strong),
                egui::StrokeKind::Inside,
            );
            painter.galley(pos2(x + 7.0, cy - t.size().y / 2.0), t, p.subtext);
        }
    }
    let mut tip = if folded {
        "Show this group's tasks".to_string()
    } else {
        "Fold this group".to_string()
    };
    if let Some(pf) = &g.prefix {
        tip.push_str(&format!(
            "\nEvery task here starts with “{pf}” — it's shown once, here"
        ));
    }
    let row = row.on_hover_text(tip);
    let check = check.on_hover_text(if all_ticked {
        "Untick this group's tasks"
    } else {
        "Tick every task in this group"
    });
    (row, check)
}

/// What a task row needs besides the task.
pub struct RowLook<'a> {
    pub cols: Cols,
    /// The key column's width (the longest key shown).
    pub key_w: f32,
    /// The group's shared "[Prefix]" (left out of the name).
    pub prefix: Option<&'a str>,
    /// Shown tasks whose parent is this one.
    pub subtasks: usize,
    /// Its number in tick order (None = not ticked).
    pub order: Option<usize>,
    /// Show tick numbers (more than one ticked).
    pub numbered: bool,
    pub depth: u8,
    /// The agent chat working on it (a chip after the name, no checkbox).
    pub busy: Option<&'a InChat>,
    /// New / reopened / assigned to you in a watched List, not seen yet (an orange chip).
    pub alert: Option<AlertKind>,
}

/// One task of the list: the row's response (click = open) and its checkbox's (tick).
pub fn task_row(
    ui: &mut egui::Ui,
    t: &Task,
    look: &RowLook,
    id: egui::Id,
) -> (egui::Response, egui::Response, Option<egui::Response>) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let row = ui.interact(rect, id.with("row"), Sense::click());
    let check = ui.interact(
        Rect::from_min_size(rect.min, vec2(CHECK_W, ROW_H)),
        id.with("check"),
        Sense::click(),
    );
    let mut chip_rect = None;
    if ui.is_rect_visible(rect) {
        chip_rect = paint_task(ui, rect, t, look, row.hovered() || check.hovered(), p);
    }
    let chip = match (chip_rect, look.busy) {
        (Some(r), Some(c)) => Some(
            ui.interact(r, id.with("chip"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("In the chat “{}” — click to open it", c.title)),
        ),
        _ => None,
    };
    let row = row.on_hover_text(hover_text(t));
    let check = check.on_hover_text(match look.busy {
        Some(c) => format!(
            "Already in the chat “{}” ({}) — open it instead of starting it again",
            c.title,
            c.state.label().to_lowercase()
        ),
        None if look.order.is_some() => "Untick".into(),
        None => "Tick it for the agent".into(),
    });
    (row, check, chip)
}

/// The colour of a task's chat chip.
pub fn chat_color(s: ChatState, p: &Palette) -> Color32 {
    match s {
        ChatState::Working => p.blue,
        ChatState::Queued(..) => p.subtext,
        ChatState::NeedsYou => p.yellow,
        ChatState::Review => p.green,
        ChatState::Done => p.faint,
    }
}

fn chat_chip_galley(painter: &egui::Painter, c: &InChat, p: &Palette) -> Arc<Galley> {
    let mut job = theme::weighted_job(
        &c.state.label(),
        11.0,
        theme::SEMIBOLD,
        chat_color(c.state, p),
    );
    job.wrap.max_rows = 1;
    painter.layout_job(job)
}

/// Width of [`paint_chat_chip`] for `c`.
fn chat_chip_width(painter: &egui::Painter, c: &InChat, p: &Palette) -> f32 {
    chat_chip_galley(painter, c, p).size().x + 26.0
}

/// "● Agent working" as a tinted chip from `x` (left), centred on `cy`; returns its rect.
fn paint_chat_chip(
    ui: &egui::Ui,
    painter: &egui::Painter,
    x: f32,
    cy: f32,
    c: &InChat,
    p: &Palette,
) -> Rect {
    let color = chat_color(c.state, p);
    let g = chat_chip_galley(painter, c, p);
    let r = Rect::from_min_size(pos2(x, cy - 10.0), vec2(g.size().x + 26.0, 20.0));
    painter.rect_filled(r, 10.0, theme::alpha(color, 0.14));
    paint_chat_mark(ui, painter, pos2(r.left() + 10.0, cy), c.state, 3.5, p);
    painter.galley(pos2(r.left() + 18.0, cy - g.size().y / 2.0), g, color);
    r
}

/// Width of [`paint_alert_chip`].
fn alert_chip_width(painter: &egui::Painter, k: AlertKind) -> f32 {
    painter
        .layout_job(theme::weighted_job(
            k.label(),
            11.0,
            theme::SEMIBOLD,
            Color32::WHITE,
        ))
        .size()
        .x
        + 26.0
}

/// "● New" in orange, from `x` (left), centred on `cy`.
fn paint_alert_chip(painter: &egui::Painter, x: f32, cy: f32, k: AlertKind, p: &Palette) -> Rect {
    let g = painter.layout_job(theme::weighted_job(
        k.label(),
        11.0,
        theme::SEMIBOLD,
        p.orange,
    ));
    let r = Rect::from_min_size(pos2(x, cy - 10.0), vec2(g.size().x + 26.0, 20.0));
    painter.rect_filled(r, 10.0, theme::alpha(p.orange, 0.14));
    painter.circle_filled(pos2(r.left() + 10.0, cy), 3.5, p.orange);
    painter.galley(pos2(r.left() + 18.0, cy - g.size().y / 2.0), g, p.orange);
    r
}

/// The chat's state as a dot (a turning arc while it works).
fn paint_chat_mark(
    ui: &egui::Ui,
    painter: &egui::Painter,
    c: egui::Pos2,
    s: ChatState,
    r: f32,
    p: &Palette,
) {
    let color = chat_color(s, p);
    match s {
        ChatState::Working => {
            painter.circle_stroke(c, r + 0.5, Stroke::new(1.6, theme::alpha(color, 0.3)));
            let t = ui.input(|i| i.time) as f32 * 5.0;
            let pts: Vec<egui::Pos2> = (0..=8)
                .map(|k| {
                    let a = t + k as f32 / 8.0 * std::f32::consts::FRAC_PI_2 * 1.3;
                    c + vec2(a.cos(), a.sin()) * (r + 0.5)
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(1.6, color)));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        ChatState::Queued(..) => {
            painter.circle_stroke(c, r, Stroke::new(1.4, color));
        }
        _ => {
            painter.circle_filled(c, r, color);
        }
    }
}

fn hover_text(t: &Task) -> String {
    let mut s = format!("{} — {}", t.key(), t.name);
    if !t.tags.is_empty() {
        let tags: Vec<&str> = t.tags.iter().map(|x| x.name.as_str()).collect();
        s.push_str(&format!("\nTags: {}", tags.join(", ")));
    }
    if !t.assignees.is_empty() {
        let names: Vec<&str> = t.assignees.iter().map(|a| a.name.as_str()).collect();
        s.push_str(&format!("\nAssignees: {}", names.join(", ")));
    }
    if !t.list.name.is_empty() {
        s.push_str(&format!("\nList: {}", t.list.name));
    }
    s
}

fn paint_task(
    ui: &egui::Ui,
    rect: Rect,
    t: &Task,
    look: &RowLook,
    hovered: bool,
    p: &Palette,
) -> Option<Rect> {
    let ticked = look.order.is_some();
    let bg = if hovered {
        p.hover
    } else if ticked {
        mix(p.base, p.accent, 0.12)
    } else {
        p.base
    };
    let painter = ui.painter_at(rect);
    if hovered || ticked {
        painter.rect_filled(rect.shrink2(vec2(0.0, 1.0)), 6.0, bg);
    }
    painter.hline(
        (rect.left() + CHECK_W)..=rect.right(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border),
    );
    let cy = rect.center().y;
    match look.busy {
        // in a chat: its state instead of a box (it can't be ticked again)
        Some(c) => paint_chat_mark(ui, &painter, pos2(rect.left() + 17.0, cy), c.state, 5.0, p),
        None => paint_check(
            &painter,
            pos2(rect.left() + 17.0, cy),
            ticked,
            false,
            look.order.filter(|_| look.numbered),
            p,
        ),
    }
    let depth = look.depth.min(MAX_DEPTH);
    let mut x = rect.left() + CHECK_W + depth as f32 * INDENT;
    if depth > 0 {
        // an elbow from the parent's ring
        let ex = x - INDENT + 7.0;
        let s = Stroke::new(1.0, p.border_strong);
        painter.line_segment([pos2(ex, rect.top()), pos2(ex, cy)], s);
        painter.line_segment([pos2(ex, cy), pos2(x - 1.0, cy)], s);
    }
    paint_status_icon(&painter, pos2(x + 7.0, cy), &t.status, p);
    x += STATUS_W;
    let key = one_line(
        &painter,
        &t.key(),
        FontId::monospace(11.0),
        p.faint,
        look.key_w,
    );
    painter.galley(pos2(x, cy - key.size().y / 2.0), key, p.faint);
    x += look.key_w + 8.0;
    let xs = look.cols.xs(rect.right());
    // name, then tags (≤ 3, then "+n") and the subtask count
    let name_left = x;
    let name_right = xs.name_right.max(name_left + 40.0);
    let name = look
        .prefix
        .map_or(t.name.as_str(), |pf| strip_prefix(&t.name, pf));
    let gap = 6.0;
    let shown_tags: Vec<&Tag> = t.tags.iter().take(3).collect();
    let more = t.tags.len().saturating_sub(shown_tags.len());
    let more_tag = Tag {
        name: format!("+{more}"),
        ..Default::default()
    };
    let mut extras: f32 = shown_tags
        .iter()
        .map(|tg| tag_width(&painter, tg) + gap)
        .sum();
    if more > 0 {
        extras += tag_width(&painter, &more_tag) + gap;
    }
    if look.subtasks > 0 {
        extras += 34.0;
    }
    let chip_w = look.busy.map_or(0.0, |c| chat_chip_width(&painter, c, p));
    if chip_w > 0.0 {
        extras += chip_w + gap;
    }
    // a task in a chat shows the chat; otherwise what happened to it
    let alert = look.alert.filter(|_| look.busy.is_none());
    let alert_w = alert.map_or(0.0, |k| alert_chip_width(&painter, k));
    if alert_w > 0.0 {
        extras += alert_w + gap;
    }
    let avail = name_right - name_left;
    let name_max = if extras > 0.0 {
        (avail - extras - 4.0).max(avail * 0.55)
    } else {
        avail
    };
    let g = one_line(
        &painter,
        name,
        FontId::proportional(13.5),
        p.text_strong,
        name_max,
    );
    let nw = g.size().x;
    painter.galley(pos2(name_left, cy - g.size().y / 2.0), g, p.text_strong);
    let mut ex = name_left + nw + 10.0;
    let mut chip = None;
    if let Some(c) = look.busy {
        if ex + chip_w <= name_right + 4.0 {
            chip = Some(paint_chat_chip(ui, &painter, ex, cy, c, p));
            ex += chip_w + gap;
        }
    }
    if let Some(k) = alert {
        if ex + alert_w <= name_right + 4.0 {
            paint_alert_chip(&painter, ex, cy, k, p);
            ex += alert_w + gap;
        }
    }
    for tg in &shown_tags {
        let w = tag_width(&painter, tg);
        if ex + w > name_right {
            break;
        }
        paint_tag(&painter, ex, cy, tg, p);
        ex += w + gap;
    }
    if more > 0 {
        let w = tag_width(&painter, &more_tag);
        if ex + w <= name_right {
            paint_tag(&painter, ex, cy, &more_tag, p);
            ex += w + gap;
        }
    }
    if look.subtasks > 0 && ex + 30.0 <= name_right {
        paint_subtasks(&painter, ex, cy, look.subtasks, p);
    }
    // assignees
    let small = FontId::proportional(12.0);
    if t.assignees.is_empty() {
        painter.circle_stroke(
            pos2(xs.assignee + 12.0, cy),
            9.5,
            Stroke::new(1.0, p.border_strong),
        );
    } else {
        let w = paint_avatars(
            &painter,
            pos2(xs.assignee + 2.0, cy),
            &t.assignees,
            3,
            10.0,
            bg,
            p,
        );
        if look.cols.names {
            let text = match t.assignees.as_slice() {
                [a] => a.name.clone(),
                [a, rest @ ..] => format!("{} +{}", a.name, rest.len()),
                [] => String::new(),
            };
            let left = xs.assignee + 2.0 + w + 6.0;
            if xs.due - left > 24.0 {
                let g = one_line(
                    &painter,
                    &text,
                    small.clone(),
                    p.subtext,
                    xs.due - left - 6.0,
                );
                painter.galley(pos2(left, cy - g.size().y / 2.0), g, p.subtext);
            }
        }
    }
    // due date
    if let Some((text, due)) = t.due.and_then(due_of) {
        let open = !t.status.finished();
        let c = match due {
            Due::Overdue if open => p.red,
            Due::Today if open => p.orange,
            _ => p.subtext,
        };
        let g = one_line(&painter, &text, small.clone(), c, look.cols.due - 8.0);
        painter.galley(pos2(xs.due + 4.0, cy - g.size().y / 2.0), g, c);
    }
    // priority
    if (1..=4).contains(&t.priority) {
        let c = priority_color(t.priority, p);
        paint_flag(&painter, xs.priority + 8.0, cy, c);
        if look.cols.prio_label {
            let g = one_line(
                &painter,
                priority_name(t.priority),
                small.clone(),
                p.text,
                look.cols.priority - 30.0,
            );
            painter.galley(pos2(xs.priority + 24.0, cy - g.size().y / 2.0), g, p.text);
        }
    }
    // list
    if look.cols.list > 0.0 && !t.list.name.is_empty() {
        let g = one_line(&painter, &t.list.name, small, p.faint, look.cols.list - 8.0);
        painter.galley(pos2(xs.list + 4.0, cy - g.size().y / 2.0), g, p.faint);
    }
    chip
}

/// Home's compact row: checkbox · status ring · name … avatars · due.
pub fn compact_row(
    ui: &mut egui::Ui,
    t: &Task,
    order: Option<usize>,
    numbered: bool,
    busy: Option<&InChat>,
    alert: Option<AlertKind>,
    id: egui::Id,
) -> (egui::Response, egui::Response, Option<egui::Response>) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), COMPACT_H), Sense::hover());
    let row = ui.interact(rect, id.with("row"), Sense::click());
    let check = ui.interact(
        Rect::from_min_size(rect.min, vec2(26.0, COMPACT_H)),
        id.with("check"),
        Sense::click(),
    );
    let mut chip_rect = None;
    if ui.is_rect_visible(rect) {
        let hovered = row.hovered() || check.hovered();
        let bg = if hovered { p.hover } else { p.raised };
        let painter = ui.painter_at(rect);
        if hovered {
            painter.rect_filled(rect, 6.0, p.hover);
        } else if order.is_some() {
            painter.rect_filled(rect, 6.0, theme::alpha(p.accent, 0.10));
        }
        let cy = rect.center().y;
        match busy {
            Some(c) => paint_chat_mark(ui, &painter, pos2(rect.left() + 12.0, cy), c.state, 4.5, p),
            None => paint_check(
                &painter,
                pos2(rect.left() + 12.0, cy),
                order.is_some(),
                false,
                order.filter(|_| numbered),
                p,
            ),
        }
        paint_status_icon(&painter, pos2(rect.left() + 34.0, cy), &t.status, p);
        let mut x = rect.right() - 6.0;
        if let Some(c) = busy {
            let w = chat_chip_width(&painter, c, p);
            chip_rect = Some(paint_chat_chip(ui, &painter, x - w, cy, c, p));
            x -= w + 8.0;
        } else if let Some(k) = alert {
            let w = alert_chip_width(&painter, k);
            paint_alert_chip(&painter, x - w, cy, k, p);
            x -= w + 8.0;
        }
        if let Some((text, due)) = t.due.and_then(due_of) {
            let open = !t.status.finished();
            let c = match due {
                Due::Overdue if open => p.red,
                Due::Today if open => p.orange,
                _ => p.subtext,
            };
            let r = painter.text(
                pos2(x, cy),
                Align2::RIGHT_CENTER,
                text,
                FontId::proportional(11.5),
                c,
            );
            x = r.left() - 8.0;
        }
        if !t.assignees.is_empty() {
            let n = t.assignees.len().min(2);
            let w = 16.0 + (n - 1) as f32 * 8.0 * 1.75;
            paint_avatars(&painter, pos2(x - w, cy), &t.assignees, 2, 8.0, bg, p);
            x -= w + 8.0;
        }
        let left = rect.left() + 46.0;
        let g = one_line(
            &painter,
            &t.name,
            FontId::proportional(13.0),
            p.text,
            (x - left - 4.0).max(20.0),
        );
        painter.galley(pos2(left, cy - g.size().y / 2.0), g, p.text);
    }
    let row = row.on_hover_text(match busy {
        Some(c) => format!(
            "{}\nAlready in the chat “{}” ({})",
            hover_text(t),
            c.title,
            c.state.label().to_lowercase()
        ),
        None => format!(
            "{}\nClick for the task · tick the box to hand it to an agent",
            hover_text(t)
        ),
    });
    let chip = match (chip_rect, busy) {
        (Some(r), Some(c)) => Some(
            ui.interact(r, id.with("chip"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("In the chat “{}” — click to open it", c.title)),
        ),
        _ => None,
    };
    (row, check, chip)
}

// ---------------------------------------------------------------------------
// Widgets for the task's detail (they take space in the layout)
// ---------------------------------------------------------------------------

/// A status pill in ClickUp's colour.
pub fn ui_status(ui: &mut egui::Ui, s: &Status) {
    if s.name.is_empty() {
        return;
    }
    let p = theme::pal(ui);
    let fill = hex(&s.color).unwrap_or(p.surface2);
    let g = caps(ui.painter(), &s.name, 11.0, on_fill(fill));
    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 16.0, 22.0), Sense::hover());
    paint_pill(
        ui.painter(),
        rect.left(),
        rect.center().y,
        &s.name,
        fill,
        on_fill(fill),
    );
}

/// ⚑ High (painted flag).
pub fn ui_priority(ui: &mut egui::Ui, n: u8) {
    let p = theme::pal(ui);
    let c = if (1..=4).contains(&n) {
        priority_color(n, p)
    } else {
        p.faint
    };
    let g =
        ui.painter()
            .layout_no_wrap(priority_name(n).into(), FontId::proportional(13.0), p.text);
    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 20.0), Sense::hover());
    paint_flag(ui.painter(), rect.left() + 1.0, rect.center().y, c);
    ui.painter().galley(
        pos2(rect.left() + 18.0, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
}

/// Avatars and names ("Mali, Ann").
pub fn ui_people(ui: &mut egui::Ui, people: &[Assignee]) {
    let p = theme::pal(ui);
    if people.is_empty() {
        ui.label(egui::RichText::new("No one").color(p.faint));
        return;
    }
    let n = people.len().min(4);
    let w = 20.0 + (n - 1) as f32 * 10.0 * 1.75;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    paint_avatars(
        ui.painter(),
        pos2(rect.left(), rect.center().y),
        people,
        4,
        10.0,
        p.base,
        p,
    );
    let names: Vec<&str> = people.iter().map(|a| a.name.as_str()).collect();
    ui.label(egui::RichText::new(names.join(", ")).color(p.text));
}

/// Tag chips.
pub fn ui_tags(ui: &mut egui::Ui, tags: &[Tag]) {
    let p = theme::pal(ui);
    for t in tags {
        let w = tag_width(ui.painter(), t);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
        paint_tag(ui.painter(), rect.left(), rect.center().y, t, p);
    }
}

/// A round avatar taking `2r` × `2r`.
pub fn ui_avatar(ui: &mut egui::Ui, name: &str, initials: &str, color: &str, r: f32) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(r * 2.0 + 2.0, r * 2.0 + 2.0), Sense::hover());
    paint_avatar(
        ui.painter(),
        rect.center(),
        r,
        name,
        initials,
        color,
        p.base,
    );
}

/// The status ring alone (subtask rows of the detail).
pub fn ui_status_icon(ui: &mut egui::Ui, s: &Status) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    paint_status_icon(ui.painter(), rect.center(), s, p);
}

/// A thin progress bar (checklists): `done` of `total`.
pub fn ui_progress(ui: &mut egui::Ui, done: usize, total: usize, width: f32) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 14.0), Sense::hover());
    let bar = Rect::from_center_size(rect.center(), vec2(width, 5.0));
    ui.painter().rect_filled(bar, 2.5, p.surface2);
    if total > 0 && done > 0 {
        let f = (done as f32 / total as f32).clamp(0.0, 1.0);
        let fill = Rect::from_min_size(bar.min, vec2(width * f, 5.0));
        ui.painter()
            .rect_filled(fill, 2.5, if done == total { p.green } else { p.accent });
    }
}
