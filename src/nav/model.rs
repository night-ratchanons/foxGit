//! The pure part of the project-first navigation: the places of level 2 (a project's AI · Git ·
//! GitHub · Code · Tasks groups, or Home's entries), what's remembered per project (last place,
//! open groups), the one-line summaries of collapsed groups, the breadcrumb and the project
//! squares' initials and colours. No egui widgets, so it's unit-tested.

use crate::agents::overview::{Group as ChatGroup, Ws};
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A group of a project's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Ai,
    Git,
    GitHub,
    Code,
    Tasks,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Ai,
        Group::Git,
        Group::GitHub,
        Group::Code,
        Group::Tasks,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Ai => "AI",
            Group::Git => "Git",
            Group::GitHub => "GitHub",
            Group::Code => "Code",
            Group::Tasks => "Tasks",
        }
    }

    /// Icon before the label (a line icon of `icons.rs`).
    pub fn icon(self) -> &'static str {
        match self {
            Group::Ai => "spark",
            Group::Git => "branch",
            Group::GitHub => "pr",
            Group::Code => "code",
            Group::Tasks => "tasks",
        }
    }
}

/// A place in a project's menu (level 2) — what level 3 shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    /// An agent chat.
    Chat(u64),
    Board,
    Automations,
    Changes,
    History,
    Pulls,
    Issues,
    Actions,
    Releases,
    /// GitHub Actions runs of the current branch.
    Ci,
    Files,
    Search,
    Tasks,
}

impl Item {
    pub fn group(self) -> Group {
        match self {
            Item::Chat(_) | Item::Board | Item::Automations => Group::Ai,
            Item::Changes | Item::History => Group::Git,
            Item::Pulls | Item::Issues | Item::Actions | Item::Releases | Item::Ci => Group::GitHub,
            Item::Files | Item::Search => Group::Code,
            Item::Tasks => Group::Tasks,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Item::Chat(_) => "Chat",
            Item::Board => "Board",
            Item::Automations => "Automations",
            Item::Changes => "Changes",
            Item::History => "History",
            Item::Pulls => "Pull requests",
            Item::Issues => "Issues",
            Item::Actions => "Actions",
            Item::Releases => "Releases",
            Item::Ci => "CI",
            Item::Files => "Files",
            Item::Search => "Search",
            Item::Tasks => "Tasks",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Item::Chat(_) => "spark",
            Item::Board => "board",
            Item::Automations => "timer",
            Item::Changes => "changes",
            Item::History => "history",
            Item::Pulls => "pr",
            Item::Issues => "gh",
            Item::Actions => "play",
            Item::Releases => "tag",
            Item::Ci => "ccheck",
            Item::Files => "folder",
            Item::Search => "search",
            Item::Tasks => "tasks",
        }
    }

    /// The item a group opens on when its shortcut / compact icon is used.
    pub fn first_of(g: Group) -> Item {
        match g {
            Group::Ai => Item::Board,
            Group::Git => Item::Changes,
            Group::GitHub => Item::Pulls,
            Group::Code => Item::Files,
            Group::Tasks => Item::Tasks,
        }
    }
}

/// An entry of the Home menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HomeItem {
    #[default]
    Overview,
    NeedsYou,
    Working,
    Ready,
    ClickUp,
    Linear,
    GitHubInbox,
    Automations,
    Board,
}

impl HomeItem {
    pub fn label(self) -> &'static str {
        match self {
            HomeItem::Overview => "Overview",
            HomeItem::NeedsYou => "Needs you",
            HomeItem::Working => "Working",
            HomeItem::Ready => "Ready for review",
            HomeItem::ClickUp => "ClickUp",
            HomeItem::Linear => "Linear",
            HomeItem::GitHubInbox => "GitHub inbox",
            HomeItem::Automations => "Automations",
            HomeItem::Board => "Board — all projects",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            HomeItem::Overview => "pulse",
            HomeItem::NeedsYou => "alert",
            HomeItem::Working => "spark",
            HomeItem::Ready => "ccheck",
            HomeItem::ClickUp => "tasks",
            HomeItem::Linear => "linear",
            HomeItem::GitHubInbox => "inbox",
            HomeItem::Automations => "timer",
            HomeItem::Board => "board",
        }
    }

    /// The chats a filtered Home view lists (None = not a chat list).
    pub fn chat_filter(self) -> Option<Option<ChatGroup>> {
        match self {
            HomeItem::NeedsYou => Some(Some(ChatGroup::NeedsYou)),
            HomeItem::Working => Some(Some(ChatGroup::Working)),
            HomeItem::Ready => Some(Some(ChatGroup::Ready)),
            HomeItem::Board => Some(None),
            _ => None,
        }
    }

    /// The Tasks page source (0 GitHub, 1 Linear, 2 ClickUp) of a task entry.
    pub fn task_source(self) -> Option<usize> {
        match self {
            HomeItem::GitHubInbox => Some(0),
            HomeItem::Linear => Some(1),
            HomeItem::ClickUp => Some(2),
            _ => None,
        }
    }

    pub fn from_source(s: usize) -> HomeItem {
        match s {
            1 => HomeItem::Linear,
            2 => HomeItem::ClickUp,
            _ => HomeItem::GitHubInbox,
        }
    }
}

/// What's on screen: level 1 (Home or a project) + level 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Home(HomeItem),
    /// Open / clone a project (the Projects pages).
    Projects,
    /// Tab index + item.
    Project(usize, Item),
}

/// The keyboard shortcuts of the navigation (with ⌘⇧ on macOS, Ctrl+Shift elsewhere).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Home,
    Group(Group),
    Search,
}

impl Jump {
    pub const ALL: [Jump; 6] = [
        Jump::Home,
        Jump::Group(Group::Ai),
        Jump::Group(Group::Git),
        Jump::Group(Group::GitHub),
        Jump::Search,
        Jump::Group(Group::Tasks),
    ];

    /// The letter after ⌘⇧ / Ctrl+Shift.
    pub fn key(self) -> char {
        match self {
            Jump::Home => 'H',
            Jump::Group(Group::Ai) => 'A',
            Jump::Group(Group::Git) => 'G',
            Jump::Group(Group::GitHub) => 'U',
            Jump::Group(Group::Code) | Jump::Search => 'F',
            Jump::Group(Group::Tasks) => 'I',
        }
    }
}

/// Where a shortcut goes in the current project, given the last place shown there: Git →
/// Changes, Search → Search, AI / GitHub / Tasks → the last place of that group, else its first
/// item. `None` = Home.
pub fn jump_target(j: Jump, last: Option<Item>) -> Option<Item> {
    Some(match j {
        Jump::Home => return None,
        Jump::Search => Item::Search,
        Jump::Group(Group::Git) => Item::Changes,
        Jump::Group(g) => last
            .filter(|x| x.group() == g)
            .unwrap_or_else(|| Item::first_of(g)),
    })
}

/// Ctrl+Shift shortcuts belong to a focused text field or terminal on Linux / Windows (copy and
/// paste in a terminal, for one); ⌘⇧ on macOS never does.
pub fn shell_keys_allowed(mac: bool, focused: bool) -> bool {
    mac || !focused
}

// ---------------------------------------------------------------------------
// Remembered per project
// ---------------------------------------------------------------------------

/// What the menu remembers about a project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjNav {
    /// The last place shown.
    pub last: Option<Item>,
    /// The last place shown in each group (a click on a folded group goes back there).
    pub recent: Vec<Item>,
}

impl ProjNav {
    /// Where a click on group `g` goes: its last place, else its first item.
    pub fn place_in(&self, g: Group) -> Item {
        self.recent
            .iter()
            .copied()
            .find(|x| x.group() == g)
            .unwrap_or_else(|| Item::first_of(g))
    }
}

/// The navigation's saved state (`Saved::nav`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavSaved {
    /// Per project, keyed by its path.
    pub projects: BTreeMap<String, ProjNav>,
    /// The menu folded to icons by hand.
    pub compact: bool,
    /// The project rail shows names next to the squares (» / «).
    pub rail_wide: bool,
    /// Groups of the project menu opened or closed by hand (▾ / ▸) — only where that differs
    /// from the default (the page's group open, the others closed).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<(Group, bool)>,
}

impl NavSaved {
    pub fn get(&self, path: &str) -> ProjNav {
        self.projects.get(path).cloned().unwrap_or_default()
    }

    pub fn entry(&mut self, path: &str) -> &mut ProjNav {
        self.projects.entry(path.to_string()).or_default()
    }

    /// Whether a group of the project menu shows its items (`current` = the page's group).
    pub fn group_open(&self, g: Group, current: bool) -> bool {
        self.groups
            .iter()
            .find(|(x, _)| *x == g)
            .map_or(current, |(_, open)| *open)
    }

    /// ▾ / ▸ on a group: open or close it, whatever page is shown.
    pub fn toggle_group(&mut self, g: Group, current: bool) {
        let open = !self.group_open(g, current);
        self.groups.retain(|(x, _)| *x != g);
        if open != current {
            self.groups.push((g, open));
        }
    }

    /// Going to a place of a group shows it, even if it was closed by hand.
    pub fn reveal(&mut self, g: Group) {
        self.groups.retain(|(x, open)| *x != g || *open);
    }

    /// Remember the place shown in a project (and in its group).
    pub fn visit(&mut self, path: &str, item: Item) {
        let e = self.entry(path);
        if e.last != Some(item) {
            e.last = Some(item);
            e.recent.retain(|x| x.group() != item.group());
            e.recent.push(item);
        }
    }
}

/// The menu folds to icons when the window is narrow (or by hand).
pub fn compact(window_w: f32, by_hand: bool) -> bool {
    by_hand || window_w < 1100.0
}

// ---------------------------------------------------------------------------
// Texts
// ---------------------------------------------------------------------------

/// Colour of a piece of a summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Faint,
    Accent,
    Yellow,
    Green,
    Red,
    /// New things in watched ClickUp Lists.
    Orange,
}

pub type Summary = Vec<(String, Tone)>;

/// AI, collapsed: "● 1 · ! 1" (working · needs you), else the number of chats.
pub fn ai_summary(working: usize, needs: usize, chats: usize) -> Summary {
    let mut v = Vec::new();
    if working > 0 {
        v.push((format!("● {working}"), Tone::Accent));
    }
    if needs > 0 {
        v.push((format!("! {needs}"), Tone::Yellow));
    }
    if v.is_empty() && chats > 0 {
        v.push((chats.to_string(), Tone::Faint));
    }
    v
}

/// Git, collapsed: "± 3" (uncommitted files), conflicts in red.
pub fn git_summary(changes: usize, conflicts: bool) -> Summary {
    match (changes, conflicts) {
        (_, true) => vec![("conflict".into(), Tone::Red)],
        (0, false) => Vec::new(),
        (n, false) => vec![(format!("± {n}"), Tone::Faint)],
    }
}

/// CI state for summaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiState {
    Passing,
    Failing,
    Running,
}

/// GitHub, collapsed: "PR 2 · CI ●".
pub fn github_summary(prs: Option<usize>, ci: Option<CiState>) -> Summary {
    let mut v = Vec::new();
    if let Some(n) = prs.filter(|n| *n > 0) {
        v.push((format!("PR {n}"), Tone::Faint));
    }
    if let Some(c) = ci {
        let tone = match c {
            CiState::Passing => Tone::Green,
            CiState::Failing => Tone::Red,
            CiState::Running => Tone::Yellow,
        };
        v.push(("CI ●".into(), tone));
    }
    v
}

/// Code, collapsed: "● dev" (what runs in the run panel).
pub fn code_summary(live: Option<&str>) -> Summary {
    match live {
        Some(t) => vec![(format!("● {t}"), Tone::Green)],
        None => Vec::new(),
    }
}

/// Tasks, collapsed: "CU 6 · GH 2 · LIN 1" (the sources that have some).
pub fn tasks_summary(
    clickup: Option<usize>,
    github: Option<usize>,
    linear: Option<usize>,
    alerts: usize,
) -> Summary {
    // new / reopened tasks in watched Lists come first, in orange
    let new = (alerts > 0).then(|| (format!("● {alerts} new"), Tone::Orange));
    new.into_iter()
        .chain(
            [("CU", clickup), ("GH", github), ("LIN", linear)]
                .into_iter()
                .filter_map(|(k, n)| {
                    n.filter(|n| *n > 0)
                        .map(|n| (format!("{k} {n}"), Tone::Faint))
                }),
        )
        .collect()
}

/// The breadcrumb: `project › group › item` (Home: `Home › entry`); `detail` names the item
/// when it's more than its kind (a chat's title, the Tasks source).
pub fn crumb(place: Place, project: &str, detail: Option<&str>) -> Vec<String> {
    match place {
        Place::Home(h) => vec!["Home".into(), h.label().into()],
        Place::Projects => vec!["Projects".into()],
        Place::Project(_, item) => {
            let last = match (item, detail) {
                (_, Some(d)) => d.to_string(),
                (i, None) => i.label().to_string(),
            };
            vec![project.to_string(), item.group().label().to_string(), last]
        }
    }
}

/// The line under a chat's title in the menu: who, then where it stands.
pub fn chat_meta(w: &Ws) -> String {
    let who = crate::shell::model::short_name(w.kind);
    let state = match w.group {
        ChatGroup::Working => match (w.step, w.terminal) {
            (Some((n, m)), _) => format!("step {n}/{m}"),
            (None, true) => "in its terminal".into(),
            (None, false) => "working".into(),
        },
        ChatGroup::NeedsYou => w.why.clone(),
        ChatGroup::Ready => format!(
            "ready · {}",
            crate::shell::model::changes_text(w.files, w.commits)
        ),
        ChatGroup::Idle => "idle".into(),
        ChatGroup::Done => "merged".into(),
    };
    if state.is_empty() {
        who.to_string()
    } else {
        format!("{who} · {state}")
    }
}

/// The text on the right of a chat row: the running time, "!" or "✓".
/// The rail's line for a project whose agents are working: "Claude working · 0:43" (one chat;
/// "step 2/3" instead of "working" for steps), "2 chats working" — None when none is.
pub fn rail_work(chats: &[&Ws]) -> Option<String> {
    let working: Vec<&&Ws> = chats
        .iter()
        .filter(|w| w.group == ChatGroup::Working)
        .collect();
    match working.as_slice() {
        [] => None,
        [w] => {
            let who = crate::shell::model::short_name(w.kind);
            let what = match w.step {
                Some((n, m)) => format!("step {n}/{m}"),
                None => "working".into(),
            };
            Some(match w.secs {
                Some(s) => format!("{who} {what} · {}", crate::shell::model::clock(s)),
                None => format!("{who} {what}"),
            })
        }
        many => Some(format!("{} chats working", many.len())),
    }
}

pub fn chat_right(w: &Ws) -> String {
    match w.group {
        ChatGroup::Working => w.secs.map(crate::shell::model::clock).unwrap_or_default(),
        ChatGroup::NeedsYou => "!".into(),
        ChatGroup::Ready => "✓".into(),
        ChatGroup::Idle | ChatGroup::Done => String::new(),
    }
}

/// Initials for every project's square, different from each other where possible: a project
/// keeps `initials(name)` unless another one has the same, then it takes its first letter with
/// a digit of its name ("askmepagev2" → "A2"), its last letter, or another letter of its name.
pub fn distinct_initials(names: &[String]) -> Vec<String> {
    let base: Vec<String> = names.iter().map(|n| initials(n)).collect();
    let mut taken: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let clash = base
            .iter()
            .enumerate()
            .any(|(j, b)| j != i && *b == base[i]);
        let mut pick = base[i].clone();
        if clash || taken.contains(&pick) {
            let chars: Vec<char> = name.chars().filter(|c| c.is_alphanumeric()).collect();
            if let Some(&first) = chars.first() {
                let first = first.to_uppercase().collect::<String>();
                // first + a digit (from the end), first + the last letter, first + any other letter
                let digits = chars.iter().rev().filter(|c| c.is_ascii_digit());
                let last = chars.iter().rev().take(1);
                let others = chars.iter().skip(1);
                let cand = digits
                    .chain(last)
                    .chain(others)
                    .map(|c| format!("{first}{}", c.to_uppercase()))
                    .find(|c| {
                        !taken.contains(c)
                            && !base.iter().enumerate().any(|(j, b)| j != i && b == c)
                    });
                if let Some(c) = cand {
                    pick = c;
                }
            }
        }
        taken.push(pick.clone());
        out.push(pick);
    }
    out
}

/// Two letters for a project's square: the first letters of its first two words ("shop-api" →
/// "SA", "FoxLayers" → "FL"), else its first two letters.
pub fn initials(name: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if ch.is_whitespace() || ch.is_ascii_punctuation() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if ch.is_uppercase() && prev_lower && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        prev_lower = ch.is_lowercase() || ch.is_numeric();
        cur.push(ch);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let out: String = match words.len() {
        0 => "?".into(),
        1 => words[0].chars().take(2).collect(),
        _ => words
            .iter()
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect(),
    };
    out.to_uppercase()
}

/// A project's colour made deep and saturated enough for white initials on it (the tab colours
/// are pastel).
pub fn square_color(c: Color32) -> Color32 {
    let lum = |c: Color32| {
        (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
    };
    let mut hsva = eframe::egui::ecolor::Hsva::from(c);
    if hsva.s < 0.72 {
        hsva.s = 0.72;
    }
    let c = Color32::from(hsva);
    let mut out = c;
    let mut k = 1.0;
    while lum(out) > 0.42 && k > 0.3 {
        k -= 0.05;
        out = Color32::from_rgb(
            (c.r() as f32 * k) as u8,
            (c.g() as f32 * k) as u8,
            (c.b() as f32 * k) as u8,
        );
    }
    out
}

/// Where a dragged project square lands: the slot under the pointer (`y` from the top of the
/// first square, `pitch` per square).
pub fn drop_index(y: f32, pitch: f32, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    ((y / pitch).floor().max(0.0) as usize).min(n - 1)
}

/// The first folders of a project's file list with a few of their files ("src" → "auth.rs ·
/// db.rs · main.rs"), for the menu's Files hint. Top-level files go under "".
pub fn top_folders(
    files: &[String],
    max_folders: usize,
    max_files: usize,
) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for f in files {
        let (dir, rest) = match f.split_once('/') {
            Some((d, r)) => (d.to_string(), r),
            None => (String::new(), f.as_str()),
        };
        if dir.starts_with('.') {
            continue;
        }
        let name = rest.rsplit('/').next().unwrap_or(rest).to_string();
        match out.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, v)) => {
                if v.len() < max_files && !v.contains(&name) {
                    v.push(name);
                }
            }
            None => out.push((dir, vec![name])),
        }
    }
    // folders first (as an editor's explorer), then loose files
    out.sort_by_key(|(d, _)| (d.is_empty(), d.to_lowercase()));
    out.truncate(max_folders);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;
    use std::path::PathBuf;

    fn ws(group: ChatGroup) -> Ws {
        Ws {
            id: 1,
            repo: PathBuf::from("/r"),
            title: "Fix login".into(),
            branch: "agent/fix".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: String::new(),
            asks: false,
            secs: None,
            step: None,
            files: 0,
            commits: 0,
            cost: 0.0,
            terminal: false,
            queued: 0,
            can_merge: false,
        }
    }

    #[test]
    fn items_belong_to_their_group() {
        assert_eq!(Item::Chat(3).group(), Group::Ai);
        assert_eq!(Item::Automations.group(), Group::Ai);
        assert_eq!(Item::History.group(), Group::Git);
        assert_eq!(Item::Ci.group(), Group::GitHub);
        assert_eq!(Item::Search.group(), Group::Code);
        assert_eq!(Item::Tasks.group(), Group::Tasks);
        for g in Group::ALL {
            assert_eq!(
                Item::first_of(g).group(),
                g,
                "a group opens on one of its own items"
            );
        }
    }

    #[test]
    fn home_entries_route_to_chat_lists_and_task_sources() {
        assert_eq!(
            HomeItem::NeedsYou.chat_filter(),
            Some(Some(ChatGroup::NeedsYou))
        );
        assert_eq!(HomeItem::Board.chat_filter(), Some(None), "every group");
        assert_eq!(HomeItem::Overview.chat_filter(), None);
        for s in 0..3 {
            assert_eq!(HomeItem::from_source(s).task_source(), Some(s));
        }
        assert_eq!(HomeItem::Automations.task_source(), None);
    }

    #[test]
    fn a_group_goes_back_to_its_last_place_per_project() {
        let mut n = NavSaved::default();
        // nothing shown yet: each group's first item
        let p = n.get("/r/shop");
        assert_eq!(p.place_in(Group::Ai), Item::Board);
        assert_eq!(p.place_in(Group::GitHub), Item::Pulls);
        n.visit("/r/shop", Item::Chat(7));
        n.visit("/r/shop", Item::Issues);
        n.visit("/r/shop", Item::History);
        let p = n.get("/r/shop");
        assert_eq!(p.last, Some(Item::History));
        assert_eq!(p.place_in(Group::Ai), Item::Chat(7));
        assert_eq!(p.place_in(Group::GitHub), Item::Issues);
        assert_eq!(p.place_in(Group::Code), Item::Files);
        // one place per group
        n.visit("/r/shop", Item::Releases);
        assert_eq!(n.get("/r/shop").recent.len(), 3);
        assert_eq!(n.get("/r/shop").place_in(Group::GitHub), Item::Releases);
        assert_eq!(
            n.get("/r/web").place_in(Group::GitHub),
            Item::Pulls,
            "another project has its own"
        );
    }

    #[test]
    fn saved_state_round_trips_and_old_state_loads() {
        let mut n = NavSaved::default();
        n.visit("/r/shop", Item::Pulls);
        n.compact = true;
        let s = serde_json::to_string(&n).unwrap();
        let back: NavSaved = serde_json::from_str(&s).unwrap();
        assert_eq!(back, n);
        let empty: NavSaved = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, NavSaved::default());
        // older state with the open / folded groups still loads (they're ignored now)
        let old: NavSaved = serde_json::from_str(
            r#"{"projects": {"/r/shop": {"last": "Pulls", "open": ["Ai", "Git"]}}, "compact": false}"#,
        )
        .unwrap();
        assert_eq!(old.get("/r/shop").last, Some(Item::Pulls));
    }

    /// ▾ / ▸: the page's group is open and the others closed unless toggled by hand; going to
    /// a place opens its group again, a group opened by hand stays open.
    #[test]
    fn groups_open_and_close_by_hand() {
        let mut n = NavSaved::default();
        assert!(n.group_open(Group::Git, true));
        assert!(!n.group_open(Group::Code, false));
        // close the page's group, open another one
        n.toggle_group(Group::Git, true);
        n.toggle_group(Group::Code, false);
        assert!(!n.group_open(Group::Git, true));
        assert!(n.group_open(Group::Code, false));
        // on another page Code stays open; Git is closed either way
        assert!(n.group_open(Group::Code, true) && !n.group_open(Group::Git, false));
        // back to the default: nothing kept
        n.toggle_group(Group::Git, true);
        assert_eq!(n.groups, [(Group::Code, true)]);
        // a group closed by hand opens again when one of its places is shown
        n.toggle_group(Group::Code, false);
        n.toggle_group(Group::GitHub, true);
        n.reveal(Group::GitHub);
        n.reveal(Group::Ai);
        assert!(n.group_open(Group::GitHub, true));
        assert!(n.groups.is_empty());
        n.toggle_group(Group::Tasks, false);
        n.reveal(Group::Tasks);
        assert!(
            n.group_open(Group::Tasks, false),
            "opened by hand stays open"
        );
        let back: NavSaved = serde_json::from_str(&serde_json::to_string(&n).unwrap()).unwrap();
        assert_eq!(back, n);
    }

    #[test]
    fn the_rail_says_when_agents_work() {
        let idle = ws(ChatGroup::Ready);
        assert_eq!(rail_work(&[&idle]), None);
        let mut one = ws(ChatGroup::Working);
        one.secs = Some(43);
        assert_eq!(
            rail_work(&[&idle, &one]).as_deref(),
            Some("Claude working · 0:43")
        );
        one.step = Some((2, 3));
        assert_eq!(
            rail_work(&[&one]).as_deref(),
            Some("Claude step 2/3 · 0:43")
        );
        let two = ws(ChatGroup::Working);
        assert_eq!(rail_work(&[&one, &two]).as_deref(), Some("2 chats working"));
    }

    #[test]
    fn summaries_of_collapsed_groups() {
        let t = |s: Summary| {
            s.into_iter()
                .map(|(t, _)| t)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        assert_eq!(t(ai_summary(1, 1, 4)), "● 1 · ! 1");
        assert_eq!(t(ai_summary(0, 0, 4)), "4");
        assert_eq!(t(ai_summary(0, 0, 0)), "");
        assert_eq!(t(git_summary(3, false)), "± 3");
        assert_eq!(t(git_summary(0, false)), "");
        assert_eq!(git_summary(2, true)[0].1, Tone::Red);
        assert_eq!(
            t(github_summary(Some(2), Some(CiState::Passing))),
            "PR 2 · CI ●"
        );
        assert_eq!(github_summary(None, Some(CiState::Failing))[0].1, Tone::Red);
        assert_eq!(t(github_summary(Some(0), None)), "");
        assert_eq!(t(code_summary(Some("dev"))), "● dev");
        assert_eq!(t(tasks_summary(Some(6), None, Some(0), 0)), "CU 6");
        assert_eq!(t(tasks_summary(Some(6), None, None, 2)), "● 2 new · CU 6");
        assert_eq!(
            t(tasks_summary(Some(6), Some(2), Some(1), 0)),
            "CU 6 · GH 2 · LIN 1"
        );
    }

    #[test]
    fn breadcrumbs() {
        assert_eq!(
            crumb(Place::Project(0, Item::Chat(2)), "shop", Some("Fix login")),
            ["shop", "AI", "Fix login"]
        );
        assert_eq!(
            crumb(Place::Project(0, Item::Changes), "shop", None),
            ["shop", "Git", "Changes"]
        );
        assert_eq!(
            crumb(Place::Project(0, Item::Tasks), "shop", Some("ClickUp")),
            ["shop", "Tasks", "ClickUp"]
        );
        assert_eq!(
            crumb(Place::Home(HomeItem::NeedsYou), "", None),
            ["Home", "Needs you"]
        );
    }

    #[test]
    fn chat_row_texts() {
        let mut w = ws(ChatGroup::Working);
        w.step = Some((2, 4));
        w.secs = Some(133);
        assert_eq!(chat_meta(&w), "Claude · step 2/4");
        assert_eq!(chat_right(&w), "2:13");
        let mut w = ws(ChatGroup::NeedsYou);
        w.why = "asks: run pnpm test?".into();
        assert_eq!(chat_meta(&w), "Claude · asks: run pnpm test?");
        assert_eq!(chat_right(&w), "!");
        let mut w = ws(ChatGroup::Ready);
        w.files = 1;
        assert_eq!(chat_meta(&w), "Claude · ready · 1 file");
        assert_eq!(chat_right(&w), "✓");
    }

    #[test]
    fn distinct_initials_for_look_alike_names() {
        let names: Vec<String> = [
            "askmepage",
            "askmepagev2",
            "askme-admin",
            "foxtrot-git",
            "shop",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got = distinct_initials(&names);
        assert_eq!(got[3], "FG", "a unique one keeps its initials");
        assert_eq!(got[1], "A2", "a digit tells it apart");
        let mut uniq = got.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), got.len(), "{got:?}");
        assert_eq!(distinct_initials(&["shop-api".into()]), ["SA"]);
    }

    #[test]
    fn initials_of_project_names() {
        assert_eq!(initials("shop-web"), "SW");
        assert_eq!(initials("FoxLayers"), "FL");
        assert_eq!(initials("mobile_app"), "MA");
        assert_eq!(initials("landing page"), "LP");
        assert_eq!(initials("api"), "AP");
        assert_eq!(initials("x"), "X");
        assert_eq!(initials("v2-site"), "VS");
        assert_eq!(initials("--"), "?");
        assert_eq!(initials("ร้านค้า"), "ร้");
    }

    #[test]
    fn square_colors_are_dark_enough_for_white_text() {
        let lum = |c: Color32| {
            (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
        };
        for c in [
            Color32::from_rgb(236, 201, 75),
            Color32::from_rgb(72, 187, 120),
            Color32::from_rgb(66, 153, 225),
        ] {
            assert!(lum(square_color(c)) <= 0.43, "{c:?}");
        }
        let deep = Color32::from_rgb(59, 91, 219);
        let d = square_color(deep);
        let near = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 3;
        assert!(
            near(d.r(), 59) && near(d.g(), 91) && near(d.b(), 219),
            "deep colours stay as they are: {d:?}"
        );
    }

    #[test]
    fn dragging_squares_reorders_projects() {
        assert_eq!(drop_index(-5.0, 52.0, 4), 0);
        assert_eq!(drop_index(60.0, 52.0, 4), 1);
        assert_eq!(drop_index(900.0, 52.0, 4), 3);
        assert_eq!(drop_index(10.0, 52.0, 0), 0);
    }

    #[test]
    fn shortcuts_and_focus() {
        assert!(shell_keys_allowed(true, true), "⌘⇧ on macOS always");
        assert!(
            !shell_keys_allowed(false, true),
            "Ctrl+Shift goes to the text field"
        );
        assert!(shell_keys_allowed(false, false));
        let keys: Vec<char> = Jump::ALL.iter().map(|j| j.key()).collect();
        assert_eq!(keys, ['H', 'A', 'G', 'U', 'F', 'I']);
    }

    #[test]
    fn shortcuts_route_to_a_place() {
        assert_eq!(jump_target(Jump::Home, Some(Item::Changes)), None);
        assert_eq!(
            jump_target(Jump::Group(Group::Git), Some(Item::History)),
            Some(Item::Changes),
            "Git always opens on Changes"
        );
        assert_eq!(
            jump_target(Jump::Group(Group::Ai), Some(Item::Chat(4))),
            Some(Item::Chat(4)),
            "back to the chat you were in"
        );
        assert_eq!(
            jump_target(Jump::Group(Group::Ai), Some(Item::Pulls)),
            Some(Item::Board),
            "another group's place: the group's first item"
        );
        assert_eq!(
            jump_target(Jump::Group(Group::GitHub), Some(Item::Ci)),
            Some(Item::Ci)
        );
        assert_eq!(jump_target(Jump::Search, None), Some(Item::Search));
        assert_eq!(
            jump_target(Jump::Group(Group::Tasks), None),
            Some(Item::Tasks)
        );
    }

    #[test]
    fn compact_menu_when_narrow() {
        assert!(compact(1000.0, false));
        assert!(!compact(1320.0, false));
        assert!(compact(1320.0, true));
    }

    #[test]
    fn top_folders_for_the_files_hint() {
        let files: Vec<String> = [
            "README.md",
            "src/main.rs",
            "src/db.rs",
            "src/auth/login.rs",
            "src/orders.rs",
            ".github/ci.yml",
            "docs/a.md",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let t = top_folders(&files, 3, 3);
        assert_eq!(t[0].0, "docs");
        assert_eq!(
            t[1],
            (
                "src".into(),
                vec!["main.rs".into(), "db.rs".into(), "login.rs".into()]
            )
        );
        assert_eq!(
            t[2],
            (String::new(), vec!["README.md".into()]),
            "loose files last"
        );
        assert!(
            !t.iter().any(|(d, _)| d == ".github"),
            "dot folders left out"
        );
    }
}
