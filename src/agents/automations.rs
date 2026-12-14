//! Automations: agent runs on a schedule (like Orca's automations). An automation is a saved
//! task — repository, agent, model, profile, prompt, base branch, options — plus a schedule
//! ("every 6h", "daily 09:00 mon-fri", "weekly fri 17:30"). Each run is a normal agent chat in
//! its own worktree and branch, titled "⏱ <name> · <time>", reviewed / merged like any other.
//!
//! No OS daemon: `Agents::poll` (called from the app's `logic()`) calls [`tick`], which starts
//! what is due and follows the runs (max runtime, "discard when nothing changed", history).
//! A run missed while FoxLayers was closed starts once at the next start (if the automation says
//! so). The schedule parser and the next-run calculator are pure and DST-safe (local time via
//! chrono), unit-tested with a made-up time zone that has a DST switch.

use super::{AgentKind, Agents, NewTask, Role, StartMode, Status};
use crate::git::Op;
use crate::theme::{self, pal};
use chrono::{DateTime, Datelike, Duration as CDuration, Local, LocalResult, NaiveDate, TimeZone};
use eframe::egui;
use egui::{vec2, RichText};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Schedules
// ---------------------------------------------------------------------------

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const EVERY_DAY: u8 = 0b111_1111;
const WEEKDAYS: u8 = 0b001_1111;
const WEEKENDS: u8 = 0b110_0000;

/// When an automation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// Every `n` hours after the last run.
    Hours(u32),
    /// At `hour:minute` local time on the days in `days` (bit 0 = Monday … bit 6 = Sunday).
    Daily { hour: u32, minute: u32, days: u8 },
    /// Once a week: `day` (0 = Monday) at `hour:minute`.
    Weekly { day: u8, hour: u32, minute: u32 },
}

fn parse_time(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let (h, m) = match s.split_once(':') {
        Some((h, m)) => (h, m),
        None => (s, "0"),
    };
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

fn parse_day(s: &str) -> Option<u8> {
    let s = s.trim().to_lowercase();
    if s.len() < 3 {
        return None;
    }
    (0..7)
        .find(|&i| s.starts_with(DAYS[i]) && DAY_NAMES[i].to_lowercase().starts_with(&s))
        .map(|i| i as u8)
}

/// "mon-fri", "mon,wed,fri", "weekdays", "weekends", "every day" → day bits.
fn parse_days(s: &str) -> Option<u8> {
    let s = s.trim().to_lowercase();
    match s.as_str() {
        "" | "every day" | "everyday" | "daily" => return Some(EVERY_DAY),
        "weekdays" | "workdays" => return Some(WEEKDAYS),
        "weekends" => return Some(WEEKENDS),
        _ => {}
    }
    let mut bits = 0u8;
    for part in s.split([',', ' ']).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (parse_day(a)?, parse_day(b)?);
                let mut d = a;
                loop {
                    bits |= 1 << d;
                    if d == b {
                        break;
                    }
                    d = (d + 1) % 7;
                }
            }
            None => bits |= 1 << parse_day(part)?,
        }
    }
    (bits != 0).then_some(bits)
}

fn days_text(bits: u8) -> String {
    match bits & EVERY_DAY {
        EVERY_DAY => String::new(),
        WEEKDAYS => "mon-fri".into(),
        WEEKENDS => "sat,sun".into(),
        b => (0..7)
            .filter(|d| b & (1 << d) != 0)
            .map(|d| DAYS[d])
            .collect::<Vec<_>>()
            .join(","),
    }
}

impl Schedule {
    /// "every 6h" / "hourly" / "daily 09:00 [mon-fri]" / "weekdays 09:00" / "weekly fri 17:30"
    /// (also "every 2 hours", "daily at 9:00 on mon,wed,fri", "every friday at 17:30").
    pub fn parse(text: &str) -> Result<Schedule, String> {
        let t = text
            .trim()
            .to_lowercase()
            .replace(" at ", " ")
            .replace(" on ", " ");
        let words: Vec<&str> = t.split_whitespace().collect();
        let bad = || {
            format!(
                "Can't read “{}” — try “every 6h”, “daily 09:00”, “daily 09:00 mon-fri” or “weekly fri 17:30”",
                text.trim()
            )
        };
        match words.as_slice() {
            ["hourly"] | ["every", "hour"] => Ok(Schedule::Hours(1)),
            ["every", n] | ["every", n, "hours" | "hour" | "h"] => {
                match n.trim_end_matches('h').parse::<u32>() {
                    Ok(n @ 1..=168) => Ok(Schedule::Hours(n)),
                    Ok(_) => Err("Every 1 to 168 hours".into()),
                    Err(_) => Err(bad()),
                }
            }
            ["every", day, time] if parse_day(day).is_some() => {
                let (hour, minute) = parse_time(time).ok_or_else(bad)?;
                Ok(Schedule::Weekly {
                    day: parse_day(day).unwrap_or(0),
                    hour,
                    minute,
                })
            }
            ["daily", time, rest @ ..] | ["every", "day", time, rest @ ..] => {
                let (hour, minute) = parse_time(time).ok_or_else(bad)?;
                let days = parse_days(&rest.join(" ")).ok_or_else(bad)?;
                Ok(Schedule::Daily { hour, minute, days })
            }
            ["weekdays", time] => {
                let (hour, minute) = parse_time(time).ok_or_else(bad)?;
                Ok(Schedule::Daily {
                    hour,
                    minute,
                    days: WEEKDAYS,
                })
            }
            ["weekly", day, time] => {
                let day = parse_day(day).ok_or_else(bad)?;
                let (hour, minute) = parse_time(time).ok_or_else(bad)?;
                Ok(Schedule::Weekly { day, hour, minute })
            }
            _ => Err(bad()),
        }
    }

    /// The canonical text (what `parse` reads back).
    pub fn text(&self) -> String {
        match *self {
            Schedule::Hours(1) => "hourly".into(),
            Schedule::Hours(n) => format!("every {n}h"),
            Schedule::Daily { hour, minute, days } => {
                let d = days_text(days);
                if d.is_empty() {
                    format!("daily {hour:02}:{minute:02}")
                } else {
                    format!("daily {hour:02}:{minute:02} {d}")
                }
            }
            Schedule::Weekly { day, hour, minute } => {
                format!("weekly {} {hour:02}:{minute:02}", DAYS[day as usize % 7])
            }
        }
    }

    /// In words, for the list.
    pub fn describe(&self) -> String {
        match *self {
            Schedule::Hours(1) => "Every hour".into(),
            Schedule::Hours(n) => format!("Every {n} hours"),
            Schedule::Daily { hour, minute, days } => match days & EVERY_DAY {
                EVERY_DAY => format!("Every day at {hour:02}:{minute:02}"),
                WEEKDAYS => format!("Mon–Fri at {hour:02}:{minute:02}"),
                b => {
                    let names: Vec<String> = (0..7)
                        .filter(|d| b & (1 << d) != 0)
                        .map(|d| DAY_NAMES[d][..3].to_string())
                        .collect();
                    format!("{} at {hour:02}:{minute:02}", names.join(", "))
                }
            },
            Schedule::Weekly { day, hour, minute } => format!(
                "Every {} at {hour:02}:{minute:02}",
                DAY_NAMES[day as usize % 7]
            ),
        }
    }

    /// The first run strictly after `after` (the last run, or when the automation was saved).
    /// Wall-clock times in `tz`: a time that doesn't exist on a DST spring-forward day runs at
    /// the first minute that does; a time that happens twice (fall back) runs once, the first
    /// time.
    pub fn next_after<Tz: TimeZone>(&self, tz: &Tz, after: &DateTime<Tz>) -> DateTime<Tz> {
        let (hour, minute, days) = match *self {
            Schedule::Hours(n) => return after.clone() + CDuration::hours(n.max(1) as i64),
            Schedule::Daily { hour, minute, days } => (hour, minute, days & EVERY_DAY),
            Schedule::Weekly { day, hour, minute } => (hour, minute, 1 << (day % 7)),
        };
        let days = if days == 0 { EVERY_DAY } else { days };
        let start = after.with_timezone(tz).date_naive();
        for offset in 0..=8 {
            let Some(date) = start.checked_add_days(chrono::Days::new(offset)) else {
                break;
            };
            if days & (1 << date.weekday().num_days_from_monday()) == 0 {
                continue;
            }
            if let Some(t) = wall_time(tz, date, hour, minute) {
                if t > *after {
                    return t;
                }
            }
        }
        // unreachable for valid schedules; don't spin
        after.clone() + CDuration::days(1)
    }
}

/// `date` at `hour:minute` in `tz`, through DST switches (see `Schedule::next_after`).
fn wall_time<Tz: TimeZone>(
    tz: &Tz,
    date: NaiveDate,
    hour: u32,
    minute: u32,
) -> Option<DateTime<Tz>> {
    let naive = date.and_hms_opt(hour, minute, 0)?;
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => Some(t),
        LocalResult::Ambiguous(first, _) => Some(first),
        LocalResult::None => {
            // in the gap: the first existing minute after it
            (1..=180).find_map(
                |m| match tz.from_local_datetime(&(naive + CDuration::minutes(m))) {
                    LocalResult::Single(t) => Some(t),
                    LocalResult::Ambiguous(t, _) => Some(t),
                    LocalResult::None => None,
                },
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Automations and their runs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RunState {
    Running,
    /// Finished with changes: a chat to review.
    Changed,
    /// Finished without changes (its chat was discarded if the automation says so).
    NoChanges,
    Failed,
    Stopped,
    /// Stopped at the automation's max runtime.
    TimedOut,
    /// Not started (agent not installed, repository gone …) — see `note`.
    Skipped,
}

/// One run of an automation (its history).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RunRecord {
    /// The agent chat (gone once discarded).
    pub task: u64,
    /// Unix seconds.
    pub started: i64,
    #[serde(default)]
    pub ended: Option<i64>,
    pub state: RunState,
    #[serde(default)]
    pub cost: f64,
    /// Files changed + commits when it finished.
    #[serde(default)]
    pub changes: (usize, usize),
    /// The agent's last message (kept after the chat is discarded — the report of a read-only run).
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Automation {
    pub id: u64,
    pub name: String,
    pub repo: PathBuf,
    pub kind: AgentKind,
    /// "" = the agent's default.
    pub model: String,
    pub profile: Option<String>,
    pub prompt: String,
    /// Schedule text (`Schedule::parse`).
    pub schedule: String,
    /// Branch the runs start from ("" = the repository's current branch).
    pub base: String,
    pub enabled: bool,
    /// Run the workspace's test command after every turn (failures go back to the agent).
    pub auto_test: bool,
    /// Open a draft pull request when a run finishes with changes.
    pub auto_pr: bool,
    /// A run that changed nothing is discarded (its last message stays in the history).
    pub discard_unchanged: bool,
    /// Plan mode: the agent reads and reports, it doesn't edit files.
    pub read_only: bool,
    /// A run missed while FoxLayers was closed starts once at the next start.
    pub catch_up: bool,
    /// Stop a run after this many minutes (0 = no limit).
    pub max_minutes: u32,
    /// Unix seconds of the last scheduled run (or when the schedule was saved): the next run is
    /// the schedule's first time after it.
    pub anchor: i64,
    /// Newest first.
    pub runs: Vec<RunRecord>,
}

impl Default for Automation {
    fn default() -> Self {
        Automation {
            id: 0,
            name: String::new(),
            repo: PathBuf::new(),
            kind: AgentKind::Claude,
            model: String::new(),
            profile: None,
            prompt: String::new(),
            schedule: "daily 09:00".into(),
            base: String::new(),
            enabled: true,
            auto_test: false,
            auto_pr: false,
            discard_unchanged: true,
            read_only: false,
            catch_up: true,
            max_minutes: 60,
            anchor: 0,
            runs: Vec::new(),
        }
    }
}

const MAX_RUNS: usize = 30;

impl Automation {
    pub fn schedule(&self) -> Result<Schedule, String> {
        Schedule::parse(&self.schedule)
    }

    /// When it runs next (`None` = off or a bad schedule).
    pub fn next_run(&self) -> Option<DateTime<Local>> {
        if !self.enabled {
            return None;
        }
        let s = self.schedule().ok()?;
        let anchor = Local.timestamp_opt(self.anchor, 0).single()?;
        Some(s.next_after(&Local, &anchor))
    }

    pub fn running(&self) -> bool {
        self.runs.iter().any(|r| r.state == RunState::Running)
    }

    fn record(&mut self, r: RunRecord) {
        self.runs.insert(0, r);
        self.runs.truncate(MAX_RUNS);
    }
}

/// Built-in templates: (name, what it does, the automation).
pub fn templates() -> Vec<(&'static str, &'static str, Automation)> {
    let mk = |name: &str, schedule: &str, prompt: &str| Automation {
        name: name.into(),
        schedule: schedule.into(),
        prompt: prompt.into(),
        ..Default::default()
    };
    vec![
        (
            "Bump dependencies",
            "Weekly: update dependencies, build, test, open a draft PR",
            Automation {
                auto_test: true,
                auto_pr: true,
                ..mk(
                    "Bump dependencies",
                    "weekly mon 09:00",
                    "Update this project's dependencies to their latest compatible versions (patch and minor releases; a major upgrade only when it needs no code changes). Build and run the tests; fix what breaks. Summarise what you updated. If nothing needs updating, change nothing and say so.",
                )
            },
        ),
        (
            "Fix flaky tests",
            "Nightly: find tests that fail now and then, fix the cause",
            Automation {
                auto_test: true,
                ..mk(
                    "Fix flaky tests",
                    "daily 03:00",
                    "Run the test suite several times to find flaky tests (tests that sometimes pass and sometimes fail). Fix the cause — don't add retries, sleeps or skips. If every test is stable, change nothing and say so.",
                )
            },
        ),
        (
            "Triage new issues (read-only report)",
            "Weekday mornings: a report on new issues, no changes",
            Automation {
                read_only: true,
                ..mk(
                    "Triage new issues",
                    "weekdays 08:30",
                    "Look at this repository's open issues opened or updated in the last day (with the `gh` CLI if it is available: `gh issue list --state open --limit 50`). For each one: a one-line summary, a label suggestion (bug / feature / question / duplicate), how hard it looks and the files most likely involved. Don't change any files. End with the three most urgent.",
                )
            },
        ),
        (
            "Update docs from code",
            "Weekly: bring README / docs in line with the code",
            Automation {
                auto_pr: true,
                ..mk(
                    "Update docs from code",
                    "weekly fri 16:00",
                    "Compare the documentation (README, docs/, doc comments of public APIs) with what the code does now. Fix what is outdated or missing, in the existing style. Don't change code behaviour. If the docs are up to date, change nothing and say so.",
                )
            },
        ),
    ]
}

/// The automations, with the page's state (`Agents::auto`).
#[derive(Default)]
pub struct Automations {
    /// Saved in the app state (`Saved::automations`).
    pub list: Vec<Automation>,
    /// Open projects (path, name) for the repository picker (set by the app).
    pub repos: Vec<(PathBuf, String)>,
    /// The first scheduler pass since FoxLayers started (missed runs are decided there).
    ticked: bool,
    /// Discarding runs that changed nothing: (chat, result of `git worktree remove`).
    cleaning: Vec<(u64, Receiver<Result<(), String>>)>,
    editor: Option<Editor>,
    selected: Option<u64>,
    delete_ask: Option<u64>,
}

struct Editor {
    a: Automation,
    error: Option<String>,
    is_new: bool,
}

impl Automations {
    fn next_id(&self) -> u64 {
        self.list.iter().map(|a| a.id).max().unwrap_or(0) + 1
    }
}

fn unix(t: &DateTime<Local>) -> i64 {
    t.timestamp()
}

/// Run every due automation and follow the running ones (from `Agents::poll`).
pub(super) fn tick(a: &mut Agents) {
    if a.auto.list.is_empty() && a.auto.cleaning.is_empty() {
        return;
    }
    tick_at(a, Local::now(), |k| k.find());
}

/// `tick` at a given time, finding agent programs with `find` (tests pass fake agents).
pub(super) fn tick_at(
    a: &mut Agents,
    now: DateTime<Local>,
    find: impl Fn(AgentKind) -> Option<PathBuf>,
) {
    let first = !a.auto.ticked;
    a.auto.ticked = true;
    let now_s = unix(&now);
    // 1. what's due
    let mut due = Vec::new();
    for au in &mut a.auto.list {
        if !au.enabled {
            continue;
        }
        let Ok(s) = au.schedule() else { continue };
        if au.anchor == 0 {
            au.anchor = now_s;
            continue;
        }
        let Some(anchor) = Local.timestamp_opt(au.anchor, 0).single() else {
            au.anchor = now_s;
            continue;
        };
        if s.next_after(&Local, &anchor) > now {
            continue;
        }
        au.anchor = now_s;
        if first && !au.catch_up {
            continue; // missed while FoxLayers was closed, and it shouldn't catch up
        }
        if au.running() {
            continue; // the last run is still going: skip this one
        }
        due.push(au.id);
    }
    for id in due {
        start(a, id, now_s, &find);
    }
    // 2. the runs
    follow(a, now_s);
    // 3. discarded runs' worktrees
    let mut gone = Vec::new();
    a.auto.cleaning.retain(|(id, rx)| match rx.try_recv() {
        Ok(r) => {
            gone.push((*id, r));
            false
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => true,
        Err(_) => false,
    });
    for (id, r) in gone {
        match r {
            Ok(()) => a.remove(id),
            Err(e) => a.notes.push((
                format!("Could not discard an automation run: {e}"),
                false,
                None,
            )),
        }
    }
    // wake up for the next run (logic() runs even while the window is hidden)
    let next = a
        .auto
        .list
        .iter()
        .filter_map(|au| au.next_run())
        .map(|t| (t - now).num_seconds().max(1) as u64)
        .min();
    let busy = a.auto.list.iter().any(|au| au.running()) || !a.auto.cleaning.is_empty();
    if let Some(secs) = next {
        a.ctx
            .request_repaint_after(Duration::from_secs(secs.min(if busy { 5 } else { 60 })));
    } else if busy {
        a.ctx.request_repaint_after(Duration::from_secs(5));
    }
}

/// Start a run of automation `id` now ("Run now" too). Returns the new chat.
pub(super) fn start(
    a: &mut Agents,
    id: u64,
    now_s: i64,
    find: &dyn Fn(AgentKind) -> Option<PathBuf>,
) -> Option<u64> {
    let au = a.auto.list.iter().find(|x| x.id == id)?.clone();
    let skip = |a: &mut Agents, why: String| {
        a.notes.push((
            format!("Automation “{}” didn't run: {why}", au.name),
            false,
            None,
        ));
        if let Some(x) = a.auto.list.iter_mut().find(|x| x.id == id) {
            x.record(RunRecord {
                task: 0,
                started: now_s,
                ended: Some(now_s),
                state: RunState::Skipped,
                cost: 0.0,
                changes: (0, 0),
                summary: String::new(),
                note: why,
            });
        }
        None
    };
    let repo = match git2::Repository::open(&au.repo) {
        Ok(r) => r,
        Err(_) => {
            return skip(
                a,
                format!("{} isn't a git repository any more", au.repo.display()),
            )
        }
    };
    let base = if au.base.trim().is_empty() {
        match repo.head() {
            Ok(h) if h.is_branch() => h.shorthand().map(String::from).unwrap_or_default(),
            Ok(h) => h.target().map(|o| o.to_string()).unwrap_or_default(),
            Err(_) => String::new(),
        }
    } else {
        au.base.trim().to_string()
    };
    if base.is_empty() || repo.revparse_single(&base).is_err() {
        return skip(a, format!("no branch “{base}” to start from"));
    }
    let Some(exe) = find(au.kind) else {
        return skip(a, format!("{} isn't installed", au.kind.name()));
    };
    let repo_name = a
        .auto
        .repos
        .iter()
        .find(|(p, _)| *p == au.repo)
        .map(|(_, n)| n.clone())
        .or_else(|| au.repo.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "repo".into());
    let task = a.create(
        NewTask {
            here: false,
            repo: au.repo.clone(),
            repo_name,
            base,
            prompt: au.prompt.clone(),
            kind: au.kind,
            also: Vec::new(),
            copies: 1,
            mode: StartMode::Chat,
            run_commands: !au.read_only,
            model: au.model.clone(),
            plan: au.read_only,
            profile: au.profile.clone(),
            auto_pr: au.auto_pr && !au.read_only,
            installed: Vec::new(),
            focus: false,
            target: None,
        },
        exe,
    );
    let when = Local
        .timestamp_opt(now_s, 0)
        .single()
        .map(|t| t.format("%b %-d %H:%M").to_string())
        .unwrap_or_default();
    if let Some(t) = a.tasks.iter_mut().find(|t| t.id == task) {
        t.title = format!("⏱ {} · {when}", au.name);
        t.x.auto_test = au.auto_test && !au.read_only && !t.x.test_cmd.trim().is_empty();
        t.push(
            Role::Info,
            format!(
                "Started by the automation “{}” ({}).",
                au.name,
                au.schedule().map(|s| s.describe()).unwrap_or_default()
            ),
        );
    }
    if let Some(x) = a.auto.list.iter_mut().find(|x| x.id == id) {
        x.record(RunRecord {
            task,
            started: now_s,
            ended: None,
            state: RunState::Running,
            cost: 0.0,
            changes: (0, 0),
            summary: String::new(),
            note: String::new(),
        });
    }
    Some(task)
}

/// Follow running runs: stop at the max runtime, record how they ended, discard empty ones.
fn follow(a: &mut Agents, now_s: i64) {
    let mut discard: Vec<(u64, PathBuf, PathBuf, String)> = Vec::new();
    for ai in 0..a.auto.list.len() {
        let (max, discard_empty, name) = {
            let au = &a.auto.list[ai];
            (au.max_minutes, au.discard_unchanged, au.name.clone())
        };
        for ri in 0..a.auto.list[ai].runs.len() {
            let rec = a.auto.list[ai].runs[ri].clone();
            if rec.state != RunState::Running {
                continue;
            }
            let Some(t) = a.tasks.iter_mut().find(|t| t.id == rec.task) else {
                // discarded / removed by hand
                let r = &mut a.auto.list[ai].runs[ri];
                r.state = RunState::Stopped;
                r.ended = Some(now_s);
                r.note = "The chat was removed".into();
                continue;
            };
            let active = t.runner.is_some()
                || t.creating.is_some()
                || t.x.testing.is_some()
                || !t.queue.is_empty();
            let r = &mut a.auto.list[ai].runs[ri];
            r.cost = t.cost;
            if active {
                if max > 0 && now_s - rec.started >= max as i64 * 60 {
                    t.queue.clear();
                    t.stop();
                    t.push(
                        Role::Info,
                        format!("Stopped by the automation after {max} min (its time limit)."),
                    );
                    r.state = RunState::TimedOut;
                    r.ended = Some(now_s);
                    r.summary = last_words(t);
                    a.notes.push((
                        format!("Automation “{name}” stopped after {max} min"),
                        false,
                        Some(t.id),
                    ));
                }
                continue;
            }
            t.refresh_changes();
            let (files, commits) = t.changes;
            r.changes = (files, commits);
            r.ended = Some(now_s);
            r.summary = last_words(t);
            r.state = match t.status {
                Status::Failed => RunState::Failed,
                Status::Stopped => RunState::Stopped,
                _ if files + commits == 0 => RunState::NoChanges,
                _ => RunState::Changed,
            };
            if r.state == RunState::NoChanges && discard_empty {
                r.note = "Nothing changed — the run was discarded".into();
                discard.push((t.id, t.repo.clone(), t.worktree.clone(), t.branch.clone()));
            }
        }
    }
    for (id, repo, wt, branch) in discard {
        if !wt.exists() {
            a.remove(id);
            continue;
        }
        let (tx, rx) = channel();
        let ctx = a.ctx.clone();
        std::thread::spawn(move || {
            let out = Op::AgentCleanup {
                worktree: wt.display().to_string(),
                branch,
                delete_branch: true,
            }
            .run(&repo);
            let _ = tx.send(if out.ok { Ok(()) } else { Err(out.text) });
            ctx.request_repaint();
        });
        a.auto.cleaning.push((id, rx));
    }
}

/// The agent's last message (cut), for the history.
fn last_words(t: &super::Task) -> String {
    let text = t
        .log
        .iter()
        .rev()
        .find(|l| l.role == Role::Agent || l.role == Role::Error)
        .map(|l| l.text.clone())
        .unwrap_or_default();
    crate::aicommit::cut_text(&text, 6000)
}

// ---------------------------------------------------------------------------
// The Automations page (Agents mode → sidebar → Automations)
// ---------------------------------------------------------------------------

fn page_id() -> egui::Id {
    egui::Id::unique("agents_automations_page")
}

/// The Agents view shows the Automations page (instead of the board) while no chat is open.
pub fn page_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(page_id())).unwrap_or(false)
}

pub fn set_page_open(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(page_id(), open));
}

fn fmt_time(unix_s: i64) -> String {
    Local
        .timestamp_opt(unix_s, 0)
        .single()
        .map(|t| t.format("%a %-d %b %H:%M").to_string())
        .unwrap_or_default()
}

fn fmt_next(t: Option<DateTime<Local>>, now: &DateTime<Local>) -> String {
    match t {
        None => "off".into(),
        Some(t) if t <= *now => "due now".into(),
        Some(t) => {
            let mins = (t - *now).num_minutes();
            let rel = if mins < 60 {
                format!("in {} min", mins.max(1))
            } else if mins < 24 * 60 {
                format!("in {} h", mins / 60)
            } else {
                format!("in {} days", mins / (24 * 60))
            };
            format!("{} ({rel})", t.format("%a %-d %b %H:%M"))
        }
    }
}

fn state_label(s: RunState, p: &theme::Palette) -> (&'static str, &'static str, egui::Color32) {
    match s {
        RunState::Running => ("⟳", "running", p.accent_hover),
        RunState::Changed => ("●", "changes to review", p.green),
        RunState::NoChanges => ("○", "no changes", p.faint),
        RunState::Failed => ("⚠", "failed", p.red),
        RunState::Stopped => ("■", "stopped", p.subtext),
        RunState::TimedOut => ("■", "time limit", p.yellow),
        RunState::Skipped => ("–", "skipped", p.yellow),
    }
}

/// The page. Returns chats to open (they open in their repository's tab).
pub(super) fn page(a: &mut Agents, ui: &mut egui::Ui, repo: &Path) {
    let now = Local::now();
    let mut run_now: Option<u64> = None;
    let mut open_chat: Option<u64> = None;
    let mut new_from: Option<Automation> = None;
    let mut edit: Option<u64> = None;
    let mut duplicate: Option<u64> = None;
    let mut toggled: Vec<(u64, bool)> = Vec::new();
    let profiles = a.profiles.clone();
    let mut snippets = crate::prompts::builtin();
    snippets.extend(a.snippets.iter().cloned());
    let installed: Vec<(AgentKind, bool)> = a.installed();
    let live: std::collections::HashMap<u64, (Status, bool)> = a
        .tasks
        .iter()
        .map(|t| (t.id, (t.status, t.runner.is_some())))
        .collect();
    let repos = {
        let mut r = a.auto.repos.clone();
        if !r.iter().any(|(p, _)| p == repo) {
            let name = repo
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            r.insert(0, (repo.to_path_buf(), name));
        }
        r
    };
    let s = &mut a.auto;
    egui::CentralPanel::default()
        .frame(theme::panel(pal(ui).base, 18, 14))
        .show(ui, |ui| {
            let p = pal(ui);
            ui.horizontal(|ui| {
                ui.label(RichText::new("⏱ Automations").size(20.0).strong().color(p.text_strong));
                let on = s.list.iter().filter(|x| x.enabled).count();
                ui.label(
                    RichText::new(format!("{} automation(s) · {on} on", s.list.len())).color(p.subtext),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = ui.button("Templates ⏷");
                    egui::Popup::menu(&r).show(|ui| {
                        ui.set_min_width(320.0);
                        for (name, what, t) in templates() {
                            if ui
                                .button(RichText::new(name).strong())
                                .on_hover_text(what)
                                .clicked()
                            {
                                new_from = Some(t);
                                ui.close();
                            }
                            ui.label(RichText::new(what).small().color(p.faint));
                            ui.add_space(4.0);
                        }
                    });
                    if theme::primary_button(ui, "✚  New automation", true).clicked() {
                        new_from = Some(Automation {
                            name: "New automation".into(),
                            ..Default::default()
                        });
                    }
                });
            });
            ui.label(
                RichText::new("Agent runs on a schedule. Each run is a normal chat in its own copy of the repository — review, merge or discard it like any other. FoxLayers has to be running (a run missed while it was closed starts at the next start).")
                    .small()
                    .color(p.subtext),
            );
            ui.add_space(10.0);
            if s.list.is_empty() && s.editor.is_none() {
                ui.label(RichText::new("START FROM A TEMPLATE").small().strong().color(p.faint));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                    for (name, what, t) in templates() {
                        egui::Frame::new()
                            .fill(p.surface0)
                            .stroke(egui::Stroke::new(1.0, p.border))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(230.0);
                                ui.label(RichText::new(name).strong().color(p.text_strong));
                                ui.label(RichText::new(what).small().color(p.subtext));
                                ui.label(
                                    RichText::new(
                                        Schedule::parse(&t.schedule).map(|x| x.describe()).unwrap_or_default(),
                                    )
                                    .small()
                                    .color(p.faint),
                                );
                                ui.add_space(4.0);
                                if ui.button("Use this").clicked() {
                                    new_from = Some(t.clone());
                                }
                            });
                    }
                });
                return;
            }
            // ---- the list
            egui::Panel::left("automation_list")
                .resizable(false)
                .exact_size(340.0)
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: 12,
                    top: 0,
                    bottom: 0,
                }))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("automation_list").auto_shrink(false).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        for au in &s.list {
                            let sel = s.selected == Some(au.id)
                                || s.editor.as_ref().is_some_and(|e| !e.is_new && e.a.id == au.id);
                            let r = egui::Frame::new()
                                .fill(if sel { p.selection } else { p.surface0 })
                                .stroke(egui::Stroke::new(1.0, if sel { p.accent } else { p.border }))
                                .corner_radius(10.0)
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let mut on = au.enabled;
                                        if ui.checkbox(&mut on, "").on_hover_text("On / off").changed() {
                                            toggled.push((au.id, on));
                                        }
                                        ui.add(egui::Label::new(RichText::new(&au.name).strong().color(p.text_strong)).truncate());
                                    });
                                    let sched = au
                                        .schedule()
                                        .map(|x| x.describe())
                                        .unwrap_or_else(|_| "bad schedule".into());
                                    let repo_name = au
                                        .repo
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    ui.label(RichText::new(format!("{sched} · {repo_name} · {}", au.kind.name())).small().color(p.subtext));
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("Next: {}", fmt_next(au.next_run(), &now))).small().color(p.faint));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui
                                                .add_enabled(!au.running(), egui::Button::new(RichText::new("▶ Run now").small()))
                                                .on_disabled_hover_text("A run is going")
                                                .clicked()
                                            {
                                                run_now = Some(au.id);
                                            }
                                        });
                                    });
                                    if let Some(last) = au.runs.first() {
                                        let (icon, text, c) = state_label(last.state, p);
                                        ui.label(
                                            RichText::new(format!("Last: {icon} {text} · {}", fmt_time(last.started)))
                                                .small()
                                                .color(c),
                                        );
                                    }
                                })
                                .response;
                            if r.interact(egui::Sense::click()).clicked() {
                                s.selected = Some(au.id);
                                s.editor = None;
                            }
                        }
                    });
                });
            // ---- the editor, or the selected automation and its runs
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                if let Some(ed) = s.editor.as_mut() {
                    match editor_ui(ui, ed, &repos, &profiles, &snippets, &installed, &now) {
                        Some(true) => {
                            let Some(ed) = s.editor.take() else { return };
                            let mut au = ed.a;
                            if ed.is_new {
                                au.id = s.next_id();
                            }
                            let id = au.id;
                            match s.list.iter_mut().find(|x| x.id == id) {
                                Some(x) => {
                                    if x.schedule != au.schedule || (!x.enabled && au.enabled) {
                                        au.anchor = unix(&now);
                                    }
                                    au.runs = std::mem::take(&mut x.runs);
                                    *x = au;
                                }
                                None => {
                                    au.anchor = unix(&now);
                                    s.list.push(au);
                                }
                            }
                            s.selected = Some(id);
                            s.editor = None;
                        }
                        Some(false) => s.editor = None,
                        None => {}
                    }
                    return;
                }
                let Some(au) = s.selected.and_then(|id| s.list.iter().find(|x| x.id == id)).or(s.list.first()) else {
                    return;
                };
                egui::ScrollArea::vertical().id_salt("automation_detail").auto_shrink(false).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&au.name).size(17.0).strong().color(p.text_strong));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Delete…").clicked() {
                                s.delete_ask = Some(au.id);
                            }
                            if ui.button("Duplicate").clicked() {
                                duplicate = Some(au.id);
                            }
                            if ui.button("Edit").clicked() {
                                edit = Some(au.id);
                            }
                            if ui.add_enabled(!au.running(), egui::Button::new("▶ Run now")).clicked() {
                                run_now = Some(au.id);
                            }
                        });
                    });
                    ui.add_space(6.0);
                    egui::Grid::new("automation_info").num_columns(2).spacing(vec2(14.0, 4.0)).show(ui, |ui| {
                        let row = |ui: &mut egui::Ui, k: &str, v: String| {
                            ui.label(RichText::new(k).color(p.faint));
                            ui.label(RichText::new(v).color(p.text));
                            ui.end_row();
                        };
                        row(ui, "Repository", au.repo.display().to_string());
                        let mut agent = au.kind.name().to_string();
                        if !au.model.is_empty() {
                            agent.push_str(&format!(" · {}", au.model));
                        }
                        if let Some(pr) = &au.profile {
                            agent.push_str(&format!(" · profile {pr}"));
                        }
                        row(ui, "Agent", agent);
                        row(ui, "Starts from", if au.base.trim().is_empty() { "the current branch".into() } else { au.base.clone() });
                        row(ui, "Schedule", au.schedule().map(|x| x.describe()).unwrap_or_else(|e| e));
                        row(ui, "Next run", fmt_next(au.next_run(), &now));
                        let mut opts = Vec::new();
                        if au.read_only {
                            opts.push("read-only (plan mode)".to_string());
                        }
                        if au.auto_test {
                            opts.push("auto-test".into());
                        }
                        if au.auto_pr {
                            opts.push("draft PR".into());
                        }
                        if au.discard_unchanged {
                            opts.push("discard when nothing changed".into());
                        }
                        if au.catch_up {
                            opts.push("catch up missed runs".into());
                        }
                        if au.max_minutes > 0 {
                            opts.push(format!("stop after {} min", au.max_minutes));
                        }
                        row(ui, "Options", if opts.is_empty() { "—".into() } else { opts.join(" · ") });
                    });
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(p.surface0)
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&au.prompt).color(p.text));
                        });
                    ui.add_space(12.0);
                    ui.label(RichText::new(format!("RUNS ({})", au.runs.len())).small().strong().color(p.faint));
                    ui.add_space(4.0);
                    if au.runs.is_empty() {
                        ui.label(RichText::new("No runs yet.").color(p.faint));
                    }
                    for (i, r) in au.runs.iter().enumerate() {
                        let state = live
                            .get(&r.task)
                            .filter(|_| r.state == RunState::Running)
                            .map(|_| RunState::Running)
                            .unwrap_or(r.state);
                        let (icon, text, c) = state_label(state, p);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon).color(c));
                            ui.label(RichText::new(fmt_time(r.started)).color(p.text));
                            let mut info = text.to_string();
                            if let Some(e) = r.ended.filter(|_| r.state != RunState::Skipped) {
                                let m = (e - r.started).max(0) / 60;
                                info.push_str(&format!(" · {} min", m.max(if e > r.started { 1 } else { 0 })));
                            }
                            if r.changes.0 + r.changes.1 > 0 {
                                info.push_str(&format!(" · {} file(s), {} commit(s)", r.changes.0, r.changes.1));
                            }
                            if r.cost > 0.0 {
                                info.push_str(&format!(" · ≈ ${:.2}", r.cost));
                            }
                            ui.label(RichText::new(info).small().color(c));
                            if !r.note.is_empty() {
                                ui.label(RichText::new(&r.note).small().color(p.faint));
                            }
                            if live.contains_key(&r.task) && ui.link(RichText::new("Open chat").small()).clicked() {
                                open_chat = Some(r.task);
                            }
                        });
                        if !r.summary.trim().is_empty() {
                            egui::CollapsingHeader::new(RichText::new("What the agent said").small().color(p.subtext))
                                .id_salt(("automation_run_summary", au.id, i))
                                .default_open(i == 0 && r.state == RunState::NoChanges)
                                .show(ui, |ui| {
                                    crate::markdown::show(ui, &r.summary);
                                });
                        }
                        ui.add_space(2.0);
                    }
                });
            });
        });
    // ---- after the frame
    let s = &mut a.auto;
    for (id, on) in toggled {
        if let Some(x) = s.list.iter_mut().find(|x| x.id == id) {
            x.enabled = on;
            if on {
                x.anchor = unix(&now); // from now on, not "missed" runs from while it was off
            }
        }
    }
    if let Some(mut t) = new_from {
        t.id = 0;
        t.repo = repo.to_path_buf();
        t.enabled = true;
        s.editor = Some(Editor {
            a: t,
            error: None,
            is_new: true,
        });
    }
    if let Some(id) = edit {
        if let Some(x) = s.list.iter().find(|x| x.id == id) {
            s.editor = Some(Editor {
                a: x.clone(),
                error: None,
                is_new: false,
            });
        }
    }
    if let Some(id) = duplicate {
        if let Some(x) = s.list.iter().find(|x| x.id == id) {
            let mut c = x.clone();
            c.name = format!("{} (copy)", c.name);
            c.runs.clear();
            s.editor = Some(Editor {
                a: c,
                error: None,
                is_new: true,
            });
        }
    }
    // delete (confirmed)
    if let Some(id) = s.delete_ask {
        let name = s
            .list
            .iter()
            .find(|x| x.id == id)
            .map(|x| x.name.clone())
            .unwrap_or_default();
        let mut close = false;
        egui::Modal::new(egui::Id::unique("automation_delete")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(format!("Delete the automation “{name}”?")).strong());
            ui.label("Its schedule and run history go. Chats it started stay.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Delete").clicked() {
                    s.list.retain(|x| x.id != id);
                    if s.selected == Some(id) {
                        s.selected = None;
                    }
                    close = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        });
        if close {
            s.delete_ask = None;
        }
    }
    if let Some(id) = run_now {
        if let Some(task) = start(a, id, unix(&now), &|k| k.find()) {
            let repo = a
                .tasks
                .iter()
                .find(|t| t.id == task)
                .map(|t| t.repo.clone());
            a.opened = repo.map(|r| (r, task));
        }
    }
    if let Some(id) = open_chat {
        a.opened = a
            .tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.repo.clone(), id));
    }
}

/// The automation form. `Some(true)` = save, `Some(false)` = cancel.
fn editor_ui(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    repos: &[(PathBuf, String)],
    profiles: &[crate::prompts::Profile],
    snippets: &[crate::prompts::Snippet],
    installed: &[(AgentKind, bool)],
    now: &DateTime<Local>,
) -> Option<bool> {
    let p = pal(ui);
    let mut result = None;
    egui::ScrollArea::vertical().id_salt("automation_editor").auto_shrink(false).show(ui, |ui| {
        let a = &mut ed.a;
        ui.label(
            RichText::new(if ed.is_new { "New automation" } else { "Edit automation" })
                .size(17.0)
                .strong()
                .color(p.text_strong),
        );
        ui.add_space(8.0);
        egui::Grid::new("automation_form").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut a.name).desired_width(360.0));
            ui.end_row();

            ui.label("Repository");
            let current = repos
                .iter()
                .find(|(p, _)| *p == a.repo)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| a.repo.display().to_string());
            egui::ComboBox::from_id_salt("automation_repo")
                .selected_text(current)
                .width(360.0)
                .show_ui(ui, |ui| {
                    for (path, name) in repos {
                        ui.selectable_value(&mut a.repo, path.clone(), name)
                            .on_hover_text(path.display().to_string());
                    }
                });
            ui.end_row();

            ui.label("Starts from");
            ui.add(
                egui::TextEdit::singleline(&mut a.base)
                    .hint_text("the current branch")
                    .desired_width(360.0),
            );
            ui.end_row();

            ui.label("Agent");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("automation_agent")
                    .selected_text(a.kind.name())
                    .show_ui(ui, |ui| {
                        for (k, ok) in installed {
                            let label = if *ok {
                                k.name().to_string()
                            } else {
                                format!("{} (not installed)", k.name())
                            };
                            if ui.selectable_label(a.kind == *k, label).clicked() && a.kind != *k {
                                a.kind = *k;
                                a.model.clear();
                                a.profile = None;
                            }
                        }
                    });
                let models = crate::prompts::models(a.kind);
                let cur = models
                    .iter()
                    .find(|m| m.0 == a.model)
                    .map(|m| m.1.to_string())
                    .unwrap_or_else(|| if a.model.is_empty() { "Default model".into() } else { a.model.clone() });
                egui::ComboBox::from_id_salt("automation_model")
                    .selected_text(format!("Model: {cur}"))
                    .show_ui(ui, |ui| {
                        for (v, label) in models {
                            ui.selectable_value(&mut a.model, v.to_string(), *label);
                        }
                        ui.separator();
                        ui.label(RichText::new("Other model id:").small().weak());
                        ui.text_edit_singleline(&mut a.model);
                    });
                let mine: Vec<&crate::prompts::Profile> = profiles.iter().filter(|x| x.kind == a.kind).collect();
                if !mine.is_empty() {
                    egui::ComboBox::from_id_salt("automation_profile")
                        .selected_text(format!("Profile: {}", a.profile.as_deref().unwrap_or("default")))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut a.profile, None, "default");
                            for pr in mine {
                                ui.selectable_value(&mut a.profile, Some(pr.name.clone()), &pr.name);
                            }
                        });
                }
            });
            ui.end_row();

            ui.label("Schedule");
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut a.schedule)
                            .hint_text("daily 09:00 mon-fri")
                            .desired_width(220.0),
                    );
                    for preset in ["every 6h", "daily 09:00", "weekdays 08:30", "weekly mon 09:00"] {
                        if ui.small_button(preset).clicked() {
                            a.schedule = preset.into();
                        }
                    }
                });
                match Schedule::parse(&a.schedule) {
                    Ok(s) => {
                        let mut t = *now;
                        let mut next = Vec::new();
                        for _ in 0..3 {
                            t = s.next_after(&Local, &t);
                            next.push(t.format("%a %-d %b %H:%M").to_string());
                        }
                        ui.label(
                            RichText::new(format!("{} — next: {}", s.describe(), next.join(", ")))
                                .small()
                                .color(p.green),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(e).small().color(p.red));
                    }
                }
            });
            ui.end_row();

            ui.label("Options");
            ui.vertical(|ui| {
                ui.checkbox(&mut a.read_only, "Read-only: plan mode, the agent reports and doesn't edit files");
                ui.add_enabled(!a.read_only, egui::Checkbox::new(&mut a.auto_test, "Auto-test: run the workspace's test command after each turn"));
                ui.add_enabled(!a.read_only, egui::Checkbox::new(&mut a.auto_pr, "Open a draft pull request when it's done (GitHub)"));
                ui.checkbox(&mut a.discard_unchanged, "Discard the run when it changed nothing (its answer stays in the history)");
                ui.checkbox(&mut a.catch_up, "Run once at start when a run was missed while FoxLayers was closed");
                ui.horizontal(|ui| {
                    ui.label("Stop a run after");
                    ui.add(egui::DragValue::new(&mut a.max_minutes).range(0..=1440).suffix(" min"));
                    ui.label(RichText::new("(0 = no limit)").small().color(p.faint));
                });
                ui.checkbox(&mut a.enabled, "On");
            });
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.label("Prompt");
        ui.add(
            egui::TextEdit::multiline(&mut a.prompt)
                .desired_rows(6)
                .desired_width(ui.available_width() - 8.0)
                .hint_text("What the agent should do on every run…"),
        );
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for sn in snippets {
                if ui
                    .add(egui::Button::new(RichText::new(&sn.name).small()).corner_radius(12.0))
                    .on_hover_text(&sn.text)
                    .clicked()
                {
                    if !a.prompt.trim().is_empty() {
                        a.prompt.push_str("\n\n");
                    }
                    a.prompt.push_str(&sn.text);
                }
            }
        });
        ui.add_space(10.0);
        if let Some(e) = &ed.error {
            ui.label(RichText::new(e).color(p.red));
        }
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Save", true).clicked() {
                ed.error = validate(&ed.a);
                if ed.error.is_none() {
                    ed.a.schedule = Schedule::parse(&ed.a.schedule).map(|s| s.text()).unwrap_or_default();
                    result = Some(true);
                }
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    result
}

/// What's wrong with an automation before it can be saved.
pub fn validate(a: &Automation) -> Option<String> {
    if a.name.trim().is_empty() {
        return Some("Give it a name".into());
    }
    if git2::Repository::open(&a.repo).is_err() {
        return Some("Pick a repository".into());
    }
    if a.prompt.trim().is_empty() {
        return Some("Write what the agent should do".into());
    }
    Schedule::parse(&a.schedule).err()
}

/// Dev only (`FOXGIT_DEMO=automations[:edit]`): made-up automations with a run history.
#[cfg(debug_assertions)]
pub fn demo(a: &mut Agents, repo: &Path, arg: &str) {
    let now = Local::now().timestamp();
    let mut list: Vec<Automation> = templates()
        .into_iter()
        .map(|(_, _, t)| t)
        .enumerate()
        .map(|(i, t)| Automation {
            id: i as u64 + 1,
            repo: repo.to_path_buf(),
            anchor: now - 3600,
            enabled: i != 3,
            ..t
        })
        .collect();
    list[0].runs = vec![
        RunRecord {
            task: 0,
            started: now - 7 * 86400,
            ended: Some(now - 7 * 86400 + 840),
            state: RunState::Changed,
            cost: 0.38,
            changes: (3, 1),
            summary: "Updated serde 1.0.210 → 1.0.219 and tokio 1.40 → 1.44. Build and tests pass."
                .into(),
            note: String::new(),
        },
        RunRecord {
            task: 0,
            started: now - 14 * 86400,
            ended: Some(now - 14 * 86400 + 300),
            state: RunState::NoChanges,
            cost: 0.06,
            changes: (0, 0),
            summary: "Everything is up to date — nothing to change.".into(),
            note: "Nothing changed — the run was discarded".into(),
        },
        RunRecord {
            task: 0,
            started: now - 21 * 86400,
            ended: Some(now - 21 * 86400),
            state: RunState::Skipped,
            cost: 0.0,
            changes: (0, 0),
            summary: String::new(),
            note: "Claude Code isn't installed".into(),
        },
    ];
    list[2].runs = vec![RunRecord {
        task: 0,
        started: now - 3600,
        ended: Some(now - 3300),
        state: RunState::NoChanges,
        cost: 0.04,
        changes: (0, 0),
        summary: "**3 new issues**\n\n1. #41 Checkout fails with an empty cart — bug, easy, `src/cart.rs`\n2. #42 Dark mode for the admin — feature, medium\n3. #43 How do I set the rate limit? — question\n\nMost urgent: #41.".into(),
        note: "Nothing changed — the run was discarded".into(),
    }];
    a.auto.list = list;
    a.auto.selected = Some(1);
    if arg == "edit" {
        let t = templates().remove(0).2;
        a.auto.editor = Some(Editor {
            a: Automation {
                repo: repo.to_path_buf(),
                ..t
            },
            error: None,
            is_new: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDateTime, Timelike};

    /// Central European time for tests: UTC+1, UTC+2 (summer) from 2026-03-29 01:00 UTC to
    /// 2026-10-25 01:00 UTC — so 02:00–03:00 local doesn't exist on Mar 29 and 02:00–03:00
    /// happens twice on Oct 25.
    #[derive(Clone, Copy, Debug)]
    struct Cet;

    fn summer_utc() -> (NaiveDateTime, NaiveDateTime) {
        (
            NaiveDate::from_ymd_opt(2026, 3, 29)
                .unwrap()
                .and_hms_opt(1, 0, 0)
                .unwrap(),
            NaiveDate::from_ymd_opt(2026, 10, 25)
                .unwrap()
                .and_hms_opt(1, 0, 0)
                .unwrap(),
        )
    }

    impl TimeZone for Cet {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Cet
        }
        fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<FixedOffset> {
            LocalResult::Single(FixedOffset::east_opt(3600).unwrap())
        }
        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
            let (w, s) = (
                FixedOffset::east_opt(3600).unwrap(),
                FixedOffset::east_opt(7200).unwrap(),
            );
            let (start, end) = summer_utc();
            let as_winter = *local - CDuration::hours(1);
            let as_summer = *local - CDuration::hours(2);
            let winter_ok = !(as_winter >= start && as_winter < end);
            let summer_ok = as_summer >= start && as_summer < end;
            match (winter_ok, summer_ok) {
                (true, true) => LocalResult::Ambiguous(s, w),
                (true, false) => LocalResult::Single(w),
                (false, true) => LocalResult::Single(s),
                (false, false) => LocalResult::None,
            }
        }
        fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
            FixedOffset::east_opt(3600).unwrap()
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let (start, end) = summer_utc();
            FixedOffset::east_opt(if *utc >= start && *utc < end {
                7200
            } else {
                3600
            })
            .unwrap()
        }
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Cet> {
        match Cet.with_ymd_and_hms(y, m, d, h, min, 0) {
            LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t,
            LocalResult::None => panic!("no such local time"),
        }
    }

    #[test]
    fn parses_schedules_and_writes_them_back() {
        let cases = [
            ("every 6h", Schedule::Hours(6), "every 6h"),
            ("Every 2 hours", Schedule::Hours(2), "every 2h"),
            ("hourly", Schedule::Hours(1), "hourly"),
            (
                "daily 9:00",
                Schedule::Daily {
                    hour: 9,
                    minute: 0,
                    days: EVERY_DAY,
                },
                "daily 09:00",
            ),
            (
                "daily at 09:30 on mon-fri",
                Schedule::Daily {
                    hour: 9,
                    minute: 30,
                    days: WEEKDAYS,
                },
                "daily 09:30 mon-fri",
            ),
            (
                "weekdays 08:30",
                Schedule::Daily {
                    hour: 8,
                    minute: 30,
                    days: WEEKDAYS,
                },
                "daily 08:30 mon-fri",
            ),
            (
                "daily 22:00 mon,wed,fri",
                Schedule::Daily {
                    hour: 22,
                    minute: 0,
                    days: 0b10101,
                },
                "daily 22:00 mon,wed,fri",
            ),
            (
                "daily 10:00 fri-mon",
                Schedule::Daily {
                    hour: 10,
                    minute: 0,
                    days: 0b1110001,
                },
                "daily 10:00 mon,fri,sat,sun",
            ),
            (
                "weekly Friday 17:30",
                Schedule::Weekly {
                    day: 4,
                    hour: 17,
                    minute: 30,
                },
                "weekly fri 17:30",
            ),
            (
                "every sunday at 7",
                Schedule::Weekly {
                    day: 6,
                    hour: 7,
                    minute: 0,
                },
                "weekly sun 07:00",
            ),
        ];
        for (text, want, canon) in cases {
            let got = Schedule::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(got, want, "{text}");
            assert_eq!(got.text(), canon, "{text}");
            assert_eq!(Schedule::parse(canon).unwrap(), want, "{canon} reads back");
        }
        for bad in [
            "",
            "sometimes",
            "every 0h",
            "every 500h",
            "daily 25:00",
            "daily 9:61",
            "weekly xyz 10:00",
            "daily 09:00 funday",
        ] {
            assert!(Schedule::parse(bad).is_err(), "{bad:?} should not parse");
        }
        assert_eq!(
            Schedule::parse("weekdays 08:30").unwrap().describe(),
            "Mon–Fri at 08:30"
        );
        assert_eq!(
            Schedule::parse("weekly fri 17:30").unwrap().describe(),
            "Every Friday at 17:30"
        );
    }

    #[test]
    fn next_runs_follow_days_and_times() {
        let daily = Schedule::parse("daily 09:00 mon-fri").unwrap();
        // Fri 2026-01-09 10:00 → Mon 12th 09:00 (skips the weekend)
        let n = daily.next_after(&Cet, &at(2026, 1, 9, 10, 0));
        assert_eq!(n, at(2026, 1, 12, 9, 0));
        // before 09:00 on a weekday → the same day
        assert_eq!(
            daily.next_after(&Cet, &at(2026, 1, 13, 8, 59)),
            at(2026, 1, 13, 9, 0)
        );
        // exactly at the run time → the next one (strictly after)
        assert_eq!(
            daily.next_after(&Cet, &at(2026, 1, 13, 9, 0)),
            at(2026, 1, 14, 9, 0)
        );
        let weekly = Schedule::parse("weekly mon 09:00").unwrap();
        assert_eq!(
            weekly.next_after(&Cet, &at(2026, 1, 12, 9, 0)),
            at(2026, 1, 19, 9, 0)
        );
        let hours = Schedule::Hours(6);
        assert_eq!(
            hours.next_after(&Cet, &at(2026, 1, 12, 21, 0)),
            at(2026, 1, 13, 3, 0)
        );
    }

    #[test]
    fn next_runs_are_dst_safe() {
        // spring forward: 02:30 doesn't exist on Sun Mar 29 → runs at 03:00 (first minute after)
        let s = Schedule::parse("daily 02:30").unwrap();
        let n = s.next_after(&Cet, &at(2026, 3, 28, 12, 0));
        assert_eq!((n.day(), n.hour(), n.minute()), (29, 3, 0));
        assert_eq!(n.offset().local_minus_utc(), 7200);
        // the next day: 02:30 summer time again
        assert_eq!(s.next_after(&Cet, &n), at(2026, 3, 30, 2, 30));
        // fall back: 02:30 happens twice on Sun Oct 25 → once, the first time
        let first = s.next_after(&Cet, &at(2026, 10, 24, 12, 0));
        assert_eq!((first.day(), first.hour(), first.minute()), (25, 2, 30));
        assert_eq!(
            first.offset().local_minus_utc(),
            7200,
            "the first 02:30 (summer time)"
        );
        let after = s.next_after(&Cet, &first);
        assert_eq!(
            (after.day(), after.hour()),
            (26, 2),
            "not again an hour later"
        );
        // a daily 09:00 keeps its wall-clock time across the switch (23 h / 25 h apart)
        let nine = Schedule::parse("daily 09:00").unwrap();
        let sat = at(2026, 3, 28, 9, 0);
        let sun = nine.next_after(&Cet, &sat);
        assert_eq!((sun.day(), sun.hour()), (29, 9));
        assert_eq!((sun - sat).num_hours(), 23);
        // every N hours is real time, whatever the clock does
        let h = Schedule::Hours(2).next_after(&Cet, &at(2026, 3, 29, 1, 30));
        assert_eq!((h.hour(), h.minute()), (4, 30));
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = crate::git::run_git(
            dir,
            &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
            None,
        );
        assert!(out.ok, "{}", out.text);
    }

    fn setup_repo() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        git(r, &["init", "-q", "-b", "main"]);
        git(r, &["config", "user.name", "T"]);
        git(r, &["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(r, &["add", "."]);
        git(r, &["commit", "-q", "-m", "first"]);
        repo
    }

    #[cfg(unix)]
    fn fake_agent(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("claude");
        std::fs::write(&exe, format!("#!/bin/sh\nIFS= read -r line\n{body}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    fn agents_in(wt_root: &Path) -> Agents {
        let ctx = egui::Context::default();
        let mut a = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        a.worktree_root = wt_root.to_path_buf();
        a
    }

    #[cfg(unix)]
    fn wait_runs(a: &mut Agents, find: &dyn Fn(AgentKind) -> Option<PathBuf>) {
        for _ in 0..800 {
            a.poll();
            tick_at(a, Local::now(), find);
            let busy = a.any_running()
                || a.auto.list.iter().any(|x| x.running())
                || !a.auto.cleaning.is_empty();
            if !busy {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("the automation run did not finish");
    }

    #[test]
    #[cfg(unix)]
    fn due_runs_start_as_chats_and_empty_ones_are_discarded() {
        let repo = setup_repo();
        let r = repo.path();
        let bin = tempfile::tempdir().unwrap();
        // changes nothing, says so
        let exe = fake_agent(
            bin.path(),
            r#"echo '{"type":"assistant","message":{"content":[{"type":"text","text":"All up to date."}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"All up to date.","total_cost_usd":0.25}'"#,
        );
        let wt_root = tempfile::tempdir().unwrap();
        let mut a = agents_in(wt_root.path());
        let now = Local::now();
        a.auto.list.push(Automation {
            id: 1,
            name: "Deps".into(),
            repo: r.to_path_buf(),
            prompt: "bump deps".into(),
            schedule: "every 1h".into(),
            anchor: now.timestamp() - 2 * 3600, // a run is overdue
            ..Default::default()
        });
        let find = |_: AgentKind| Some(exe.clone());
        tick_at(&mut a, now, find);
        assert_eq!(a.tasks.len(), 1, "the overdue run started");
        let t = &a.tasks[0];
        assert!(t.title.starts_with("⏱ Deps · "), "{}", t.title);
        assert!(t.runner.is_some());
        let branch = t.branch.clone();
        assert_eq!(a.auto.list[0].runs[0].state, RunState::Running);
        assert_eq!(a.auto.list[0].anchor, now.timestamp());
        // not due again right away
        tick_at(&mut a, now + CDuration::minutes(1), find);
        assert_eq!(a.tasks.len(), 1);
        wait_runs(&mut a, &find);
        let rec = &a.auto.list[0].runs[0];
        assert_eq!(rec.state, RunState::NoChanges);
        assert_eq!(rec.summary, "All up to date.");
        assert!((rec.cost - 0.25).abs() < 1e-9);
        assert!(a.tasks.is_empty(), "the empty run's chat is gone");
        let branches = crate::git::run_git(r, &["branch".to_string()], None).text;
        assert!(
            !branches.contains(&branch),
            "its branch is deleted: {branches}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn runs_with_changes_stay_and_long_runs_stop_at_the_limit() {
        let repo = setup_repo();
        let r = repo.path();
        let bin = tempfile::tempdir().unwrap();
        let exe = fake_agent(
            bin.path(),
            r#"echo changed > b.txt
echo '{"type":"result","subtype":"success","is_error":false,"result":"Done."}'"#,
        );
        let wt_root = tempfile::tempdir().unwrap();
        let mut a = agents_in(wt_root.path());
        a.auto.list.push(Automation {
            id: 7,
            name: "Docs".into(),
            repo: r.to_path_buf(),
            prompt: "update docs".into(),
            schedule: "daily 09:00".into(),
            ..Default::default()
        });
        let find = |_: AgentKind| Some(exe.clone());
        let task = start(&mut a, 7, Local::now().timestamp(), &find).expect("Run now starts it");
        wait_runs(&mut a, &find);
        let rec = &a.auto.list[0].runs[0];
        assert_eq!(rec.state, RunState::Changed, "{rec:?}");
        assert_eq!(rec.changes.0, 1);
        assert!(a.tasks.iter().any(|t| t.id == task), "kept for review");

        // a run that takes too long is stopped at max_minutes
        let slow = fake_agent(bin.path(), "exec sleep 30");
        let find_slow = |_: AgentKind| Some(slow.clone());
        a.auto.list[0].max_minutes = 1;
        let started = Local::now().timestamp() - 120; // "started two minutes ago"
        let slow_id = start(&mut a, 7, started, &find_slow).unwrap();
        // wait until the agent process is running (so stopping it kills it)
        for _ in 0..400 {
            let t = a.tasks.iter().find(|t| t.id == slow_id).unwrap();
            let spawned = t
                .runner
                .as_ref()
                .is_some_and(|r| r.child.lock().map(|c| c.is_some()).unwrap_or(false));
            if spawned {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        tick_at(&mut a, Local::now(), find_slow);
        let rec = &a.auto.list[0].runs[0];
        assert_eq!(rec.state, RunState::TimedOut);
        wait_runs(&mut a, &find_slow);

        // an agent that isn't installed: skipped, with the reason
        start(&mut a, 7, Local::now().timestamp(), &|_| None);
        let rec = &a.auto.list[0].runs[0];
        assert_eq!(rec.state, RunState::Skipped);
        assert!(rec.note.contains("isn't installed"), "{}", rec.note);
    }

    #[test]
    fn missed_runs_catch_up_once_or_wait_for_the_next_time() {
        let repo = setup_repo();
        let wt_root = tempfile::tempdir().unwrap();
        let mut a = agents_in(wt_root.path());
        let now = Local::now();
        let old = now.timestamp() - 3 * 86400; // FoxLayers was closed for three days
        for (id, catch_up) in [(1, false), (2, true)] {
            a.auto.list.push(Automation {
                id,
                name: format!("a{id}"),
                repo: repo.path().to_path_buf(),
                prompt: "x".into(),
                schedule: "every 1h".into(),
                catch_up,
                anchor: old,
                ..Default::default()
            });
        }
        // no agent installed: a started run shows up as "skipped" in the history
        tick_at(&mut a, now, |_| None);
        assert!(a.auto.list[0].runs.is_empty(), "no catch-up: nothing ran");
        assert_eq!(
            a.auto.list[0].anchor,
            now.timestamp(),
            "waits for the next time"
        );
        assert_eq!(a.auto.list[1].runs.len(), 1, "catch-up: once, not 72 times");
        // later passes aren't "the first one" any more
        a.auto.list[0].anchor = old;
        tick_at(&mut a, now, |_| None);
        assert_eq!(a.auto.list[0].runs.len(), 1);
        // turned off: never runs
        a.auto.list[1].enabled = false;
        a.auto.list[1].anchor = old;
        tick_at(&mut a, now, |_| None);
        assert_eq!(a.auto.list[1].runs.len(), 1);
    }

    #[test]
    fn validation_and_templates() {
        let repo = setup_repo();
        for (_, _, t) in templates() {
            let t = Automation {
                repo: repo.path().to_path_buf(),
                ..t
            };
            assert_eq!(validate(&t), None, "{}", t.name);
        }
        let bad = Automation {
            name: "x".into(),
            repo: repo.path().to_path_buf(),
            prompt: "do".into(),
            schedule: "whenever".into(),
            ..Default::default()
        };
        assert!(validate(&bad).is_some());
        assert!(validate(&Automation {
            repo: PathBuf::from("/nope"),
            ..bad.clone()
        })
        .is_some());
        // saved and read back; old saves without new fields still load
        let text = serde_json::to_string(&bad).unwrap();
        let back: Automation = serde_json::from_str(&text).unwrap();
        assert_eq!(back, bad);
        let old: Automation = serde_json::from_str(r#"{"id":3,"name":"n"}"#).unwrap();
        assert_eq!(old.id, 3);
        assert!(old.enabled && old.discard_unchanged);
    }
}
