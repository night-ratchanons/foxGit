//! The pure part of the navigation: the places of a project (`Item`, grouped as AI · Git ·
//! GitHub · Code · Tasks for the shortcuts) or of Home (`HomeItem`), the tabs a project has open
//! (`Tab`), what's remembered per project (last place, last place per group, open tabs), the
//! texts of chat rows and the project squares' initials and colours. No egui widgets, so it's
//! unit-tested.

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
    /// The New chat page: a big message box, what's going on, the project's tasks.
    NewChat,
}

impl Item {
    pub fn group(self) -> Group {
        match self {
            Item::Chat(_) | Item::Board | Item::Automations | Item::NewChat => Group::Ai,
            Item::Changes | Item::History => Group::Git,
            Item::Pulls | Item::Issues | Item::Actions | Item::Releases | Item::Ci => Group::GitHub,
            Item::Files | Item::Search => Group::Code,
            Item::Tasks => Group::Tasks,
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
    /// Mission control: every chat of every project, live (`mission.rs`).
    Dashboard,
}

impl HomeItem {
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

/// A tab of a project's tab strip: a chat, or one of the project's pages. Changes and History
/// share the Git tab, GitHub's lists the GitHub tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Chat(u64),
    /// Changes, History and GitHub's lists.
    Git,
    /// Saved by an earlier version: becomes the Git tab (`ProjNav::prune`).
    GitHub,
    /// The project's New chat page.
    NewChat,
    Files,
    Search,
    Tasks,
    Board,
    Automations,
}

impl Tab {
    /// The tab a place is shown in.
    pub fn of(item: Item) -> Tab {
        match item {
            Item::Chat(id) => Tab::Chat(id),
            Item::Changes | Item::History => Tab::Git,
            // GitHub's lists live in the Git tab too
            Item::Pulls | Item::Issues | Item::Actions | Item::Releases | Item::Ci => Tab::Git,
            Item::Files => Tab::Files,
            Item::Search => Tab::Search,
            Item::Tasks => Tab::Tasks,
            Item::Board => Tab::Board,
            Item::Automations => Tab::Automations,
            Item::NewChat => Tab::NewChat,
        }
    }

    /// The label of a page's tab (a chat's tab shows the chat's title).
    pub fn label(self) -> &'static str {
        match self {
            Tab::Chat(_) => "Chat",
            Tab::Git => "Git",
            Tab::GitHub => "GitHub",
            Tab::Files => "Files",
            Tab::Search => "Search",
            Tab::Tasks => "Tasks",
            Tab::Board => "Board",
            Tab::Automations => "Automations",
            Tab::NewChat => "New chat",
        }
    }

    /// A line icon of `icons.rs`.
    pub fn icon(self) -> &'static str {
        match self {
            Tab::Chat(_) => "spark",
            Tab::Git => "branch",
            Tab::GitHub => "pr",
            Tab::Files => "folder",
            Tab::Search => "search",
            Tab::Tasks => "tasks",
            Tab::Board => "board",
            Tab::Automations => "timer",
            Tab::NewChat => "plus",
        }
    }
}

/// What the menu remembers about a project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjNav {
    /// The last place shown.
    pub last: Option<Item>,
    /// The last place shown in each group (a click on a folded group goes back there).
    pub recent: Vec<Item>,
    /// The project's open tabs, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<Tab>,
}

impl ProjNav {
    /// What a click on a tab shows: the chat, or the tab's last place (Changes or History in
    /// the Git tab, the last list in the GitHub tab).
    pub fn item_of(&self, tab: Tab) -> Item {
        match tab {
            Tab::Chat(id) => Item::Chat(id),
            // the Git tab: the last of Changes / History / GitHub's lists shown
            Tab::Git | Tab::GitHub => self
                .recent
                .iter()
                .rev()
                .copied()
                .find(|x| Tab::of(*x) == Tab::Git)
                .unwrap_or(Item::Changes),
            Tab::NewChat => Item::NewChat,
            Tab::Files => Item::Files,
            Tab::Search => Item::Search,
            Tab::Tasks => Item::Tasks,
            Tab::Board => Item::Board,
            Tab::Automations => Item::Automations,
        }
    }

    /// Close a tab; returns the tab to show instead when it was the shown one (its right-hand
    /// neighbour, else the left one; `None` = no tab left).
    pub fn close(&mut self, tab: Tab, shown: bool) -> Option<Tab> {
        let at = self.tabs.iter().position(|t| *t == tab)?;
        self.tabs.remove(at);
        if !shown {
            return None;
        }
        self.tabs
            .get(at)
            .or_else(|| at.checked_sub(1).and_then(|k| self.tabs.get(k)))
            .copied()
    }

    /// The New chat page started its chat: the chat takes the page's tab.
    pub fn replace(&mut self, from: Tab, to: Tab) {
        let Some(at) = self.tabs.iter().position(|t| *t == from) else {
            return;
        };
        if self.tabs.contains(&to) {
            self.tabs.remove(at);
        } else {
            self.tabs[at] = to;
        }
    }

    /// Drop chat tabs whose chat is gone (merged, discarded).
    pub fn prune(&mut self, alive: impl Fn(u64) -> bool) {
        // a GitHub tab saved by an earlier version is the Git tab now
        for t in &mut self.tabs {
            if *t == Tab::GitHub {
                *t = Tab::Git;
            }
        }
        let mut seen = Vec::new();
        self.tabs.retain(|t| {
            let keep = match t {
                Tab::Chat(id) => alive(*id),
                _ => true,
            } && !seen.contains(t);
            seen.push(*t);
            keep
        });
    }
}

/// The navigation's saved state (`Saved::nav`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavSaved {
    /// Per project, keyed by its path.
    pub projects: BTreeMap<String, ProjNav>,
    /// Chats hidden from the sidebar by hand (they stay on the Inbox and the board; opening one
    /// shows it again).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<u64>,
    /// Chats pinned to the top of their project in the sidebar.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<u64>,
    /// When each chat was last looked at (Unix seconds): one whose `Ws::since` (the end of its
    /// last turn / its last ask) is later is unread.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<u64, i64>,
    /// The sidebar's project groups, in their order (projects without one come after them).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ProjectGroup>,
}

/// A group of projects in the sidebar ("Foxa", "Personal" …).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectGroup {
    pub name: String,
    /// Index into `GROUP_COLORS`.
    pub color: usize,
    /// Folded: only its header shows (with what needs you inside).
    pub collapsed: bool,
    /// Its projects' paths.
    pub projects: Vec<String>,
}

/// Colours a group can have (RGB), picked from its header's menu.
pub const GROUP_COLORS: [(u8, u8, u8); 8] = [
    (45, 106, 85),   // green (the accent)
    (59, 130, 246),  // blue
    (139, 92, 246),  // violet
    (236, 72, 153),  // pink
    (239, 68, 68),   // red
    (245, 158, 11),  // amber
    (20, 184, 166),  // teal
    (107, 114, 128), // grey
];

impl NavSaved {
    // ---- pinned chats

    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(k) = self.pinned.iter().position(|p| *p == id) {
            self.pinned.remove(k);
        } else {
            self.pinned.push(id);
        }
    }

    pub fn is_pinned(&self, id: u64) -> bool {
        self.pinned.contains(&id)
    }

    // ---- read / unread

    /// A chat seen in the list: the first time it counts as read (so nothing lights up after
    /// an update); `shown` = it's on screen now, so whatever it says is read.
    pub fn observe(&mut self, id: u64, since: Option<i64>, shown: bool, now: i64) {
        let at = since.unwrap_or(0);
        let e = self.seen.entry(id).or_insert(at);
        if shown {
            *e = (*e).max(at).max(now);
        }
    }

    /// It said something (ended a turn / asked) after it was last looked at.
    pub fn unread(&self, id: u64, since: Option<i64>) -> bool {
        match (since, self.seen.get(&id)) {
            (Some(s), Some(seen)) => s > *seen,
            _ => false,
        }
    }

    /// Forget chats that are gone (keeps the saved state small).
    pub fn prune_seen(&mut self, alive: &[u64]) {
        if self.seen.len() > alive.len() + 50 {
            self.seen.retain(|id, _| alive.contains(id));
        }
        self.pinned.retain(|id| alive.contains(id));
    }

    // ---- project groups

    /// The group a project is in.
    pub fn group_of(&self, path: &str) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.projects.iter().any(|p| p == path))
    }

    /// Put a project in a group (None = out of every group).
    pub fn move_to_group(&mut self, path: &str, group: Option<usize>) {
        for g in &mut self.groups {
            g.projects.retain(|p| p != path);
        }
        if let Some(g) = group.and_then(|k| self.groups.get_mut(k)) {
            g.projects.push(path.to_string());
        }
    }

    /// A new group (its colour the next one along); returns its index.
    pub fn add_group(&mut self, name: &str) -> usize {
        let color = self.groups.len() % GROUP_COLORS.len();
        self.groups.push(ProjectGroup {
            name: name.trim().to_string(),
            color,
            collapsed: false,
            projects: Vec::new(),
        });
        self.groups.len() - 1
    }

    /// Remove a group; its projects stay, out of any group.
    pub fn remove_group(&mut self, k: usize) {
        if k < self.groups.len() {
            self.groups.remove(k);
        }
    }

    /// Where a project sorts: its group's place, projects without one last.
    pub fn group_rank(&self, path: &str) -> usize {
        self.group_of(path).unwrap_or(self.groups.len())
    }

    /// Hide a chat from the sidebar.
    pub fn hide(&mut self, id: u64) {
        if !self.hidden.contains(&id) {
            self.hidden.push(id);
        }
    }

    pub fn is_hidden(&self, id: u64) -> bool {
        self.hidden.contains(&id)
    }

    pub fn get(&self, path: &str) -> ProjNav {
        self.projects.get(path).cloned().unwrap_or_default()
    }

    pub fn entry(&mut self, path: &str) -> &mut ProjNav {
        self.projects.entry(path.to_string()).or_default()
    }

    /// Remember the place shown in a project (and in its group); its tab opens when it isn't
    /// (a new tab goes right after the one it was opened from).
    pub fn visit(&mut self, path: &str, item: Item) {
        // a hidden chat that's opened shows in the sidebar again
        if let Item::Chat(id) = item {
            self.hidden.retain(|h| *h != id);
        }
        let e = self.entry(path);
        let tab = Tab::of(item);
        if !e.tabs.contains(&tab) {
            let at = e
                .last
                .and_then(|l| e.tabs.iter().position(|t| *t == Tab::of(l)))
                .map_or(e.tabs.len(), |k| k + 1);
            e.tabs.insert(at, tab);
        }
        if e.last != Some(item) {
            e.last = Some(item);
            e.recent.retain(|x| x.group() != item.group());
            e.recent.push(item);
        }
    }
}

// ---------------------------------------------------------------------------
// Texts
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;
    use std::path::PathBuf;

    #[test]
    fn unread_pins_and_groups() {
        let mut n = NavSaved::default();
        // first sight counts as read; a later turn end makes it unread until it's shown
        n.observe(7, Some(100), false, 500);
        assert!(!n.unread(7, Some(100)));
        assert!(n.unread(7, Some(200)));
        n.observe(7, Some(200), true, 600);
        assert!(!n.unread(7, Some(200)));
        assert!(!n.unread(8, Some(10)), "never seen = read");
        // pins
        n.toggle_pin(7);
        assert!(n.is_pinned(7));
        n.toggle_pin(7);
        assert!(!n.is_pinned(7));
        n.toggle_pin(9);
        n.prune_seen(&[7]);
        assert!(!n.is_pinned(9), "a pin of a chat that's gone is dropped");
        // groups
        let a = n.add_group(" Foxa ");
        let b = n.add_group("Personal");
        assert_eq!(n.groups[a].name, "Foxa");
        assert_ne!(n.groups[a].color, n.groups[b].color);
        n.move_to_group("/p/one", Some(b));
        n.move_to_group("/p/one", Some(a));
        assert_eq!(n.group_of("/p/one"), Some(a));
        assert!(
            n.groups[b].projects.is_empty(),
            "a project is in one group only"
        );
        assert_eq!(n.group_rank("/p/two"), 2, "no group = after every group");
        n.remove_group(a);
        assert_eq!(n.group_of("/p/one"), None);
        assert_eq!(n.groups.len(), 1);
        // older saves (no new fields) still load
        let old: NavSaved = serde_json::from_str(r#"{"projects":{},"hidden":[3]}"#).unwrap();
        assert_eq!(old.hidden, vec![3]);
        assert!(old.groups.is_empty() && old.pinned.is_empty());
    }

    fn ws(group: ChatGroup) -> Ws {
        Ws {
            id: 1,
            repo: PathBuf::from("/r"),
            title: "Fix login".into(),
            said: String::new(),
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
            bg: 0,
            since: None,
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
        for g in [
            Group::Ai,
            Group::Git,
            Group::GitHub,
            Group::Code,
            Group::Tasks,
        ] {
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
    fn a_project_remembers_its_last_place_in_each_group() {
        let mut n = NavSaved::default();
        n.visit("/r/shop", Item::Chat(7));
        n.visit("/r/shop", Item::Issues);
        n.visit("/r/shop", Item::History);
        assert_eq!(n.get("/r/shop").last, Some(Item::History));
        // one place per group
        n.visit("/r/shop", Item::Releases);
        assert_eq!(n.get("/r/shop").recent.len(), 3);
        assert_eq!(n.get("/r/shop").item_of(Tab::Git), Item::Releases);
        assert_eq!(n.get("/r/web").last, None, "another project has its own");
    }

    #[test]
    fn places_open_tabs_that_remember_their_page() {
        let mut n = NavSaved::default();
        n.visit("/r/shop", Item::Chat(7));
        n.visit("/r/shop", Item::History);
        n.visit("/r/shop", Item::Changes);
        n.visit("/r/shop", Item::Issues);
        let p = n.get("/r/shop");
        // Changes and History share the Git tab
        // … and GitHub's lists too: the Git tab shows the last of them
        assert_eq!(p.tabs, vec![Tab::Chat(7), Tab::Git]);
        assert_eq!(p.item_of(Tab::Git), Item::Issues);
        assert_eq!(p.item_of(Tab::Chat(7)), Item::Chat(7));
        // a tab opened from the chat goes right after it
        n.visit("/r/shop", Item::Chat(7));
        n.visit("/r/shop", Item::Files);
        assert_eq!(
            n.get("/r/shop").tabs,
            vec![Tab::Chat(7), Tab::Files, Tab::Git]
        );
        n.visit("/r/shop", Item::History);
        assert_eq!(n.get("/r/shop").item_of(Tab::Git), Item::History);
        // a project that never showed Git opens it on Changes
        assert_eq!(n.get("/r/web").item_of(Tab::Git), Item::Changes);
        n.visit("/r/web", Item::NewChat);
        assert_eq!(n.get("/r/web").tabs, vec![Tab::NewChat]);
        assert_eq!(n.get("/r/web").item_of(Tab::NewChat), Item::NewChat);
    }

    #[test]
    fn hidden_chats_show_again_when_opened() {
        let mut n = NavSaved::default();
        n.hide(7);
        n.hide(7);
        assert_eq!(n.hidden, vec![7]);
        assert!(n.is_hidden(7) && !n.is_hidden(8));
        n.visit("/r/shop", Item::Chat(8));
        assert!(n.is_hidden(7), "another chat");
        n.visit("/r/shop", Item::Chat(7));
        assert!(!n.is_hidden(7));
        // saved only when there's something hidden; older state loads
        assert!(!serde_json::to_string(&n).unwrap().contains("hidden"));
        n.hide(3);
        let back: NavSaved = serde_json::from_str(&serde_json::to_string(&n).unwrap()).unwrap();
        assert_eq!(back, n);
    }

    #[test]
    fn closing_a_tab_shows_its_neighbour() {
        let mut p = ProjNav {
            tabs: vec![Tab::Chat(1), Tab::Git, Tab::Files],
            ..Default::default()
        };
        // the shown one: the tab on its right
        assert_eq!(p.close(Tab::Git, true), Some(Tab::Files));
        // the last one: the tab on its left
        assert_eq!(p.close(Tab::Files, true), Some(Tab::Chat(1)));
        // a tab in the background: nothing else changes
        p.tabs.push(Tab::Tasks);
        assert_eq!(p.close(Tab::Tasks, false), None);
        assert_eq!(p.tabs, vec![Tab::Chat(1)]);
        assert_eq!(p.close(Tab::Chat(1), true), None, "no tab left");
        assert_eq!(p.close(Tab::Git, true), None, "not open");
        // chats that are gone lose their tabs
        p.tabs = vec![Tab::Chat(1), Tab::Git, Tab::Chat(2)];
        p.prune(|id| id == 2);
        assert_eq!(p.tabs, vec![Tab::Git, Tab::Chat(2)]);
        // an earlier version's GitHub tab joins the Git tab
        p.tabs = vec![Tab::GitHub, Tab::Files, Tab::Git];
        p.prune(|_| true);
        assert_eq!(p.tabs, vec![Tab::Git, Tab::Files]);
        // the New chat page's tab becomes the chat it started
        p.tabs = vec![Tab::Git, Tab::NewChat];
        p.replace(Tab::NewChat, Tab::Chat(9));
        assert_eq!(p.tabs, vec![Tab::Git, Tab::Chat(9)]);
        p.tabs.push(Tab::NewChat);
        p.replace(Tab::NewChat, Tab::Chat(9));
        assert_eq!(
            p.tabs,
            vec![Tab::Git, Tab::Chat(9)],
            "already open: the page's tab goes"
        );
        p.tabs = vec![Tab::Git, Tab::Chat(2)];
        // tabs are saved, and state from before tabs still loads
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<ProjNav>(&s).unwrap(), p);
        let old: ProjNav = serde_json::from_str(r#"{"last":{"Chat":3},"recent":[]}"#).unwrap();
        assert!(old.tabs.is_empty());
    }

    #[test]
    fn saved_state_round_trips_and_old_state_loads() {
        let mut n = NavSaved::default();
        n.visit("/r/shop", Item::Pulls);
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
}
