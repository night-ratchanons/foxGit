//! The pure parts of the chat workbench (no egui), unit-tested below:
//!
//! - [`tool`] reads one tool line (`Edit src/a.rs`, `$ cargo test` …) and [`rows`] groups the
//!   tool lines of a turn into one [`Activity`] row ("6 actions · Read … · Edited … · Ran …");
//! - [`TurnStats`] is the summary card after a turn ([`Meta::Turn`] on an info line; older
//!   FoxLayers versions just show its text), [`turn_files`] / [`tests_passed`] fill it;
//! - [`primary`] picks the header's main button and [`status`] its status pill;
//! - [`live`] is the "● editing tests/orders.rs" line while the agent works;
//! - [`via`] / [`split_queued`] the meta line over your messages, [`trailing`] /
//!   [`message`] the composer's `@` / `/` menus and what it sends.

use super::super::overview::Group;
use super::super::{Line, Role, Status};

/// Extra facts on a chat line (saved with it; `None` on lines of older chats).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Meta {
    /// How one of your messages was sent ("step 2 of 4 · sent automatically" …).
    Via(String),
    /// The summary card after a turn.
    Turn(TurnStats),
    /// On an error line: the agent isn't signed in — drawn as a card with Sign in
    /// (`signin.rs`).
    SignIn,
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Outcome {
    #[default]
    Done,
    Failed,
    Stopped,
}

/// The tests Auto-test ran after a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Tests {
    pub ok: bool,
    /// How many passed, when the output says.
    pub passed: Option<u32>,
}

/// What the turn summary card shows.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TurnStats {
    pub outcome: Outcome,
    /// Files the agent edited in the turn.
    pub files: usize,
    pub secs: u64,
    /// Cost of the turn (API prices), 0 when unknown.
    pub cost: f64,
    pub tests: Option<Tests>,
}

impl TurnStats {
    /// The card as one line of text ("Turn done · 2 files · tests ✓ 41 passed · 1m 12s · $0.18").
    pub fn text(&self) -> String {
        let mut v = vec![match self.outcome {
            Outcome::Done => "Turn done".to_string(),
            Outcome::Failed => "Turn failed".to_string(),
            Outcome::Stopped => "Stopped".to_string(),
        }];
        if self.files > 0 {
            v.push(plural(self.files, "file"));
        }
        if let Some(t) = &self.tests {
            v.push(tests_text(t));
        }
        v.push(duration(self.secs));
        if self.cost >= 0.005 {
            v.push(format!("${:.2}", self.cost));
        }
        v.join(" · ")
    }
}

/// "tests ✓ 41 passed" / "tests ✗ failed".
pub fn tests_text(t: &Tests) -> String {
    match (t.ok, t.passed) {
        (true, Some(n)) => format!("tests ✓ {n} passed"),
        (true, None) => "tests ✓ pass".into(),
        (false, _) => "tests ✗ failed".into(),
    }
}

/// "1 file" / "3 files".
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// "42s", "1m 12s", "1h 03m".
pub fn duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, secs % 3600 / 60)
    }
}

/// "2:13" (a running clock).
pub fn clock(secs: u64) -> String {
    if secs < 3600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
    }
}

// ---------------------------------------------------------------------------
// Tool lines → activity rows
// ---------------------------------------------------------------------------

/// What one tool line did (the parsers write `Edit p`, `Read p`, `$ cmd`, `Search q`,
/// `Fetch u`, `Update the plan`, `Sub-agent: …`, or `name: arg`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    Read(String),
    Edit(String),
    Run(String),
    Search(String),
    Fetch(String),
    Plan,
    Agent(String),
    Other(String),
}

pub fn tool(line: &str) -> Tool {
    let l = line.trim();
    let rest = |p: &str| l.strip_prefix(p).map(|r| r.trim().to_string());
    if let Some(c) = rest("$ ") {
        return Tool::Run(c);
    }
    for p in ["Edit ", "MultiEdit ", "Write ", "NotebookEdit "] {
        if let Some(x) = rest(p) {
            return Tool::Edit(x);
        }
    }
    if let Some(x) = rest("Read ") {
        return Tool::Read(x);
    }
    for p in ["Run ", "Ran "] {
        if let Some(x) = rest(p) {
            return Tool::Run(x);
        }
    }
    for p in ["Glob ", "Grep ", "Search "] {
        if let Some(x) = rest(p) {
            return Tool::Search(x.trim_matches(['\u{201C}', '\u{201D}']).to_string());
        }
    }
    if let Some(x) = rest("Fetch ") {
        return Tool::Fetch(x);
    }
    if l == "Update the plan" {
        return Tool::Plan;
    }
    if let Some(x) = rest("Sub-agent:") {
        return Tool::Agent(x);
    }
    // generic "name: arg" (agents whose tool names vary)
    if let Some((name, arg)) = l.split_once(": ") {
        let n = name.to_lowercase();
        let arg = arg.trim().to_string();
        if ["bash", "shell", "command", "exec", "terminal"]
            .iter()
            .any(|k| n.contains(k))
        {
            return Tool::Run(arg);
        }
        if ["edit", "write", "patch", "replace", "create"]
            .iter()
            .any(|k| n.contains(k))
        {
            return Tool::Edit(arg);
        }
        if n.contains("read") || n == "view" || n == "cat" {
            return Tool::Read(arg);
        }
        if ["grep", "glob", "search", "find"]
            .iter()
            .any(|k| n.contains(k))
        {
            return Tool::Search(arg);
        }
    }
    Tool::Other(l.to_string())
}

/// Tool calls in a row, shown as one line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    /// Log index of its first line (its key: expanded or not).
    pub first: usize,
    /// Log indexes of its lines (tool calls and their errors).
    pub lines: Vec<usize>,
    /// Files read / edited, commands run, searches, the rest — each once, in order.
    pub reads: Vec<String>,
    pub edits: Vec<String>,
    pub runs: Vec<String>,
    pub searches: Vec<String>,
    pub other: Vec<String>,
    /// Tool calls (not counting error lines).
    pub calls: usize,
    /// "Tool error: …" lines among them.
    pub errors: usize,
}

fn push_once(v: &mut Vec<String>, s: String) {
    if !s.is_empty() && !v.contains(&s) {
        v.push(s);
    }
}

impl Activity {
    fn add(&mut self, i: usize, l: &Line) {
        self.lines.push(i);
        if l.role != Role::Tool {
            self.errors += 1;
            return;
        }
        self.calls += 1;
        match tool(&l.text) {
            Tool::Read(p) => push_once(&mut self.reads, p),
            Tool::Edit(p) => push_once(&mut self.edits, p),
            Tool::Run(c) => push_once(&mut self.runs, c),
            Tool::Search(q) => push_once(&mut self.searches, q),
            Tool::Fetch(u) => push_once(&mut self.other, format!("fetched {u}")),
            Tool::Plan => push_once(&mut self.other, "updated the plan".into()),
            Tool::Agent(d) => push_once(&mut self.other, format!("sub-agent {d}")),
            Tool::Other(x) => push_once(&mut self.other, x),
        }
    }
}

/// A tool's error note (Claude Code reports them on their own line).
fn is_tool_error(l: &Line) -> bool {
    l.role == Role::Info && l.text.starts_with("Tool error:")
}

/// What the conversation draws: plain lines, and tool calls in a row grouped into one.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Line(usize),
    Activity(Activity),
}

impl Row {
    /// Log index of the row's first line.
    pub fn first(&self) -> usize {
        match self {
            Row::Line(i) => *i,
            Row::Activity(a) => a.first,
        }
    }
}

pub fn rows(log: &[Line]) -> Vec<Row> {
    let mut out = Vec::new();
    let mut cur: Option<Activity> = None;
    for (i, l) in log.iter().enumerate() {
        let joins = l.role == Role::Tool || (cur.is_some() && is_tool_error(l));
        if joins {
            let a = cur.get_or_insert_with(|| Activity {
                first: i,
                ..Default::default()
            });
            a.add(i, l);
            continue;
        }
        if let Some(a) = cur.take() {
            out.push(Row::Activity(a));
        }
        out.push(Row::Line(i));
    }
    if let Some(a) = cur.take() {
        out.push(Row::Activity(a));
    }
    out
}

/// Index of the message that started the turn running now (or the last one).
pub fn turn_start(log: &[Line]) -> Option<usize> {
    log.iter().rposition(|l| l.role == Role::You)
}

/// Files the agent edited since `from` (each once).
pub fn turn_files(log: &[Line], from: usize) -> Vec<String> {
    let mut v = Vec::new();
    for l in log.iter().skip(from).filter(|l| l.role == Role::Tool) {
        if let Tool::Edit(p) = tool(&l.text) {
            push_once(&mut v, p);
        }
    }
    v
}

/// "42 lines · 3,210 characters" under a long message (None for a short one).
pub fn length_note(text: &str) -> Option<String> {
    let lines = text.lines().count();
    let chars = text.chars().count();
    if lines < 6 && chars < 400 {
        return None;
    }
    let mut digits = chars.to_string();
    let mut i = digits.len() as isize - 3;
    while i > 0 {
        digits.insert(i as usize, ',');
        i -= 3;
    }
    Some(format!("{} · {digits} characters", plural(lines, "line")))
}

/// A long message shown folded: its first lines (None = short enough to show whole).
pub fn folded(text: &str, max_lines: usize, max_chars: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines + 2 && text.chars().count() <= max_chars + 200 {
        return None;
    }
    let mut out = String::new();
    for l in lines.iter().take(max_lines) {
        if out.chars().count() + l.chars().count() > max_chars {
            let room = max_chars.saturating_sub(out.chars().count());
            out.extend(l.chars().take(room));
            out.push('…');
            return Some(out);
        }
        out.push_str(l);
        out.push('\n');
    }
    Some(out.trim_end().to_string())
}

/// Extensions of the files an answer can show: pictures, pages, SVG, PDF.
const SHOWN_EXT: [&str; 12] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "svgz", "pdf", "html", "htm",
];

/// Files an answer points at that can be shown — pictures, pages, SVG, PDF — in order, each
/// once: `code` spans, Markdown images and links, and bare paths ("Saved to out/a.png.").
/// Addresses (`https://…`) aren't files; `file://` ones are.
pub fn mentioned_files(text: &str) -> Vec<String> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r#"`([^`\n]+)`|\]\(\s*<([^>\n]+)>|\]\(\s*([^)\s]+)|([^\s`()\[\]<>"'*|,;]+)"#,
        )
        .expect("valid regex")
    });
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let raw = (1..=4).find_map(|k| c.get(k)).map_or("", |m| m.as_str());
        if let Some(p) = clean_mention(raw) {
            push_once(&mut out, p);
        }
    }
    out
}

/// A mention as a path, when it names a file that can be shown.
fn clean_mention(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    // `--out=shots/a.png` → the value
    if let Some((_, v)) = s.rsplit_once('=') {
        s = v;
    }
    if let Some(r) = s.strip_prefix("file://") {
        s = r;
    } else if s.contains("://") {
        return None;
    }
    s = s.trim_start_matches(['(', '[', '"', '\'', '*', '_', '<', '@']);
    s = s.trim_end_matches([
        '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'', '*', '_',
    ]);
    // "index.html:12" → the file
    if let Some((f, line)) = s.rsplit_once(':') {
        if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) {
            s = f;
            if let Some((f2, l2)) = s.rsplit_once(':') {
                if !l2.is_empty() && l2.chars().all(|c| c.is_ascii_digit()) {
                    s = f2;
                }
            }
        }
    }
    let s = s.strip_prefix("./").unwrap_or(s);
    if s.is_empty() || s.len() > 300 || s.starts_with('-') || s.contains(['$', '{', '}', '\n']) {
        return None;
    }
    let (stem, ext) = s.rsplit_once('.')?;
    let name = stem.rsplit('/').next().unwrap_or(stem);
    if name.is_empty() || !SHOWN_EXT.contains(&ext.to_ascii_lowercase().as_str()) {
        return None;
    }
    Some(s.to_string())
}

/// How many tests passed, from a test run's output (cargo test — every "test result" line
/// added up —, jest / vitest "Tests: … N passed", pytest "N passed in …").
pub fn tests_passed(out: &str) -> Option<u32> {
    let passed_in = |line: &str| -> Option<u32> {
        let i = line.find(" passed")?;
        line[..i]
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok())
    };
    let cargo: Vec<u32> = out
        .lines()
        .filter(|l| l.contains("test result:"))
        .filter_map(passed_in)
        .collect();
    if !cargo.is_empty() {
        return Some(cargo.iter().sum());
    }
    out.lines()
        .rev()
        .filter(|l| {
            let t = l.trim_start();
            !t.starts_with("Test Suites") && !t.starts_with("Test Files")
        })
        .find_map(passed_in)
}

// ---------------------------------------------------------------------------
// The header
// ---------------------------------------------------------------------------

/// The header's main button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    /// ■ Stop (Esc) — a turn is running.
    Stop,
    /// Review & merge ▾ — finished with changes.
    Review,
    /// Answer — it waits for you.
    Answer,
    /// Sign in… — the agent isn't signed in ([`sign_in_pending`]).
    SignIn,
    None,
}

/// Chats saved before sign-in cards (0.6.5) kept the agent's "Not logged in · Please run /login"
/// as an answer: a short line that says so, right before a failed turn's card, becomes the card.
pub fn upgrade_sign_in_lines(log: &mut [Line]) {
    for i in 0..log.len().saturating_sub(1) {
        let failed_next =
            matches!(&log[i + 1].meta, Some(Meta::Turn(s)) if s.outcome == Outcome::Failed);
        let l = &log[i];
        if failed_next
            && l.meta.is_none()
            && matches!(l.role, Role::Agent | Role::Error)
            && l.text.len() < 120
            && crate::agents::signin::failed_text(&l.text)
        {
            log[i].role = Role::Error;
            log[i].meta = Some(Meta::SignIn);
        }
    }
}

/// The last turn failed because the agent isn't signed in — a [`Meta::SignIn`] line with
/// nothing sent after it but commands (`/login` …): its index, and the message that failed (to
/// send again). From the log, so it holds after a restart.
pub fn sign_in_pending(log: &[Line]) -> Option<(usize, String)> {
    let i = log
        .iter()
        .rposition(|l| matches!(l.meta, Some(Meta::SignIn)))?;
    let sent_since = log[i + 1..]
        .iter()
        .any(|l| l.role == Role::You && !l.text.trim_start().starts_with('/'));
    if sent_since {
        return None;
    }
    let msg = log[..i]
        .iter()
        .rev()
        .find(|l| l.role == Role::You && !l.text.trim_start().starts_with('/'))
        .map(|l| split_queued(&l.text).0.trim().to_string())
        .unwrap_or_default();
    Some((i, msg))
}

/// `running` = a headless turn runs now (only that can be stopped).
pub fn primary(running: bool, group: Group) -> Primary {
    if running {
        return Primary::Stop;
    }
    match group {
        Group::Ready => Primary::Review,
        Group::NeedsYou => Primary::Answer,
        _ => Primary::None,
    }
}

/// Colour of a status pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Working,
    Attention,
    Ready,
    Failed,
    Done,
    Quiet,
}

/// What the chat is doing, for the header's pill.
#[derive(Clone, Copy, Debug, Default)]
pub struct Doing {
    /// Seconds into the running turn.
    pub secs: Option<u64>,
    pub testing: bool,
    /// Its copy of the repository is being made.
    pub creating: bool,
}

/// The status pill: "● Working 2:13", "Needs you", "Ready for review", "Failed" …
pub fn status(group: Group, st: Status, d: Doing) -> (String, Tone) {
    if let Some(s) = d.secs {
        return (format!("● Working {}", clock(s)), Tone::Working);
    }
    if d.creating {
        return ("● Making its copy".into(), Tone::Working);
    }
    if d.testing {
        return ("● Running the tests".into(), Tone::Working);
    }
    match group {
        Group::Working => ("● Working in its terminal".into(), Tone::Working),
        Group::NeedsYou if st == Status::Failed => ("Failed".into(), Tone::Failed),
        Group::NeedsYou => ("Needs you".into(), Tone::Attention),
        Group::Ready => ("Ready for review".into(), Tone::Ready),
        Group::Done => ("Merged".into(), Tone::Done),
        Group::Idle if st == Status::Stopped => ("Stopped".into(), Tone::Quiet),
        Group::Idle => ("Idle".into(), Tone::Quiet),
    }
}

// ---------------------------------------------------------------------------
// The live line
// ---------------------------------------------------------------------------

/// What the agent is doing right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    /// "editing", "reading", "running", "searching", "writing", "thinking" …
    pub verb: &'static str,
    pub target: String,
    /// The file being edited (marked in the Changes tab).
    pub editing: Option<String>,
}

impl Live {
    #[cfg(test)]
    fn text(&self) -> String {
        if self.target.is_empty() {
            self.verb.to_string()
        } else {
            format!("{} {}", self.verb, self.target)
        }
    }
}

/// From the lines of the running turn: its latest tool call, or its words.
pub fn live(log: &[Line]) -> Live {
    let from = turn_start(log).map_or(0, |i| i + 1);
    let last = log[from.min(log.len())..]
        .iter()
        .rev()
        .find(|l| matches!(l.role, Role::Tool | Role::Agent));
    let mk = |verb, target: String| Live {
        verb,
        target,
        editing: None,
    };
    match last {
        None => mk("thinking…", String::new()),
        Some(l) if l.role == Role::Agent => mk("writing…", String::new()),
        Some(l) => match tool(&l.text) {
            Tool::Edit(p) => Live {
                verb: "editing",
                target: p.clone(),
                editing: Some(p),
            },
            Tool::Read(p) => mk("reading", p),
            Tool::Run(c) => mk("running", c),
            Tool::Search(q) => mk("searching", q),
            Tool::Fetch(u) => mk("fetching", u),
            Tool::Plan => mk("planning", String::new()),
            Tool::Agent(d) => mk("sub-agent:", d),
            Tool::Other(x) => mk("using", x),
        },
    }
}

// ---------------------------------------------------------------------------
// Your messages and the composer
// ---------------------------------------------------------------------------

/// The meta line over one of your messages, after "You · ".
pub fn via(l: &Line) -> Option<String> {
    if let Some(Meta::Via(v)) = &l.meta {
        return Some(v.clone());
    }
    let t = l.text.as_str();
    if t.contains("\nClickUp task id:") {
        Some("from ClickUp".into())
    } else if t.starts_with("Review comments on your changes") {
        Some("review comments".into())
    } else if t.starts_with("The tests failed (`") {
        Some("auto-test · sent automatically".into())
    } else if t.starts_with("A reviewer (") {
        Some("from the reviewer".into())
    } else {
        None
    }
}

/// A message typed while the agent was busy ends with "(queued — …)": the text, and that note.
pub fn split_queued(text: &str) -> (&str, Option<&str>) {
    match text.rfind("\n(queued — ") {
        Some(i) if text.ends_with(')') => (&text[..i], Some(&text[i + 2..text.len() - 1])),
        _ => (text, None),
    }
}

/// The message sent from the composer: the text, then the attached files and images as `@`
/// mentions (the chips over the text).
pub fn message(text: &str, attached: &[String]) -> String {
    let mut msg = text.trim().to_string();
    if !attached.is_empty() && !msg.is_empty() {
        msg.push_str("\n\n");
    }
    for m in attached {
        crate::agents::attach::add_mention(&mut msg, m);
    }
    msg.trim_end().to_string()
}

/// What is being typed after `sigil` at the end of the text ("@ord", "/plan"), when the sigil
/// starts a word. `None` when there is no such word (or it has a space / a further slash).
pub fn trailing(text: &str, sigil: char) -> Option<&str> {
    let i = text.rfind(sigil)?;
    let before_ok = text[..i]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let rest = &text[i + sigil.len_utf8()..];
    let clean = !rest.contains(char::is_whitespace) && !(sigil == '/' && rest.contains('/'));
    (before_ok && clean).then_some(rest)
}

/// Snippets whose name matches what was typed after "/" (every word, any case).
pub fn snippet_hits<'a>(
    snippets: &'a [crate::prompts::Snippet],
    q: &str,
) -> Vec<&'a crate::prompts::Snippet> {
    let q = q.to_lowercase();
    snippets
        .iter()
        .filter(|s| {
            let n = s.name.to_lowercase().replace([' ', '&', '-'], "");
            q.is_empty() || n.contains(&q) || s.name.to_lowercase().contains(&q)
        })
        .collect()
}

/// A ClickUp task handed to the chat (`clickup::work::task_prompt`): what its message shows
/// folded — the task's key, name, facts line and link.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskCard {
    pub key: String,
    pub name: String,
    /// "Status: In progress · Priority: High · List: Sprint 24" ("" = none).
    pub facts: String,
    pub url: String,
}

/// The task card of a message that hands the chat a ClickUp task (None = a plain message).
pub fn task_card(text: &str) -> Option<TaskCard> {
    let mut lines = text.lines();
    let first = lines.next()?.strip_prefix("Work on ClickUp task ")?;
    let (key, name) = first.split_once(": ")?;
    let (mut url, mut facts) = (String::new(), String::new());
    for l in lines.take(4) {
        if let Some(u) = l.strip_prefix("Link: ") {
            url = u.trim().to_string();
        } else if ["Status: ", "Priority: ", "List: "]
            .iter()
            .any(|k| l.starts_with(k))
        {
            facts = l.trim().to_string();
        }
    }
    Some(TaskCard {
        key: key.trim().to_string(),
        name: name.trim().to_string(),
        facts,
        url,
    })
}

/// What a chat's PR & CI tab shows about its branch on GitHub (the app reads it,
/// `workbench::set_chat_git`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatGit {
    /// The project has a GitHub remote and an account to read it with.
    pub github: bool,
    /// The chat's branch is on the remote.
    pub pushed: bool,
    /// The commit CI ran on (the remote branch's tip, else the local one).
    pub sha: Option<String>,
    pub pr: Option<PrBrief>,
    /// None = not read yet (or not pushed).
    pub checks: Option<Vec<CheckBrief>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrBrief {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub draft: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckLight {
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckBrief {
    pub name: String,
    pub light: CheckLight,
    pub url: Option<String>,
}

/// What "Fix the failing checks" puts in the message box.
pub fn fix_checks_text(branch: &str, failed: &[&CheckBrief]) -> String {
    let names: Vec<String> = failed
        .iter()
        .map(|c| match &c.url {
            Some(u) => format!("- {} ({u})", c.name),
            None => format!("- {}", c.name),
        })
        .collect();
    format!(
        "CI failed on {branch}:\n{}\nRead the failing runs' logs (`gh run view <id> --log-failed`), find the cause and fix it. Run the same checks locally before you finish.",
        names.join("\n")
    )
}

/// A task `#` in the message box offers (the app hands them over every frame,
/// `workbench::set_task_picks`).
#[derive(Clone, Debug, PartialEq)]
pub struct TaskPick {
    /// "CU-86a1", "#12".
    pub key: String,
    pub name: String,
    /// Where it's from and its state ("ClickUp · In progress").
    pub detail: String,
    pub act: PickAct,
}

/// What picking a task does.
#[derive(Clone, Debug, PartialEq)]
pub enum PickAct {
    /// A ClickUp task (its id): read in full, linked to the chat and sent as its next step.
    ClickUp(String),
    /// Text put in the message box (a GitHub issue, a Linear issue).
    Text(String),
}

/// Tasks matching what was typed after "#" (key or name, any case), at most `max`.
pub fn task_hits<'a>(picks: &'a [TaskPick], q: &str, max: usize) -> Vec<&'a TaskPick> {
    let q = q.to_lowercase();
    let mut v: Vec<&TaskPick> = picks
        .iter()
        .filter(|t| {
            q.is_empty() || t.key.to_lowercase().contains(&q) || t.name.to_lowercase().contains(&q)
        })
        .collect();
    // keys that start with it first
    v.sort_by_key(|t| !t.key.to_lowercase().trim_start_matches('#').starts_with(&q));
    v.truncate(max);
    v
}

/// Files matching what was typed after "@" (case-insensitive), at most `max`.
pub fn file_hits<'a>(files: &'a [String], q: &str, max: usize) -> Vec<&'a str> {
    let q = q.to_lowercase();
    let mut v: Vec<&str> = files
        .iter()
        .filter(|f| q.is_empty() || f.to_lowercase().contains(&q))
        .map(|f| f.as_str())
        .collect();
    // file names that start with it first, then shorter paths
    v.sort_by_key(|f| {
        let name = f.rsplit('/').next().unwrap_or(f).to_lowercase();
        (!name.starts_with(&q), f.len())
    });
    v.truncate(max);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_fold_and_count() {
        assert_eq!(length_note("Fix the login loop"), None);
        let brief: String = (1..=40).map(|k| format!("{k}. a step\n")).collect();
        assert_eq!(
            length_note(&brief).as_deref(),
            Some("40 lines · 431 characters")
        );
        assert_eq!(
            length_note(&"ก".repeat(1234)).as_deref(),
            Some("1 line · 1,234 characters")
        );
        // folded: its first lines; short enough (a couple of lines over) shows whole
        let f = folded(&brief, 12, 1200).unwrap();
        assert!(f.starts_with("1. a step\n") && f.ends_with("12. a step"));
        assert_eq!(folded("one\ntwo", 12, 1200), None);
        let fourteen: String = (1..=14).map(|k| format!("{k}\n")).collect();
        assert_eq!(folded(&fourteen, 12, 1200), None);
        // one huge line: cut at the characters
        let f = folded(&"x".repeat(5000), 12, 1200).unwrap();
        assert_eq!(f.chars().count(), 1201);
        assert!(f.ends_with('…'));
    }

    #[test]
    fn answers_point_at_files_to_show() {
        // the answer that made mock-ups: `code` spans, in order, each once
        let text = "ผมทำ mockup หน้าแทงหวยไว้ 2 ภาพ\n\n- **Desktop:** `.foxgit/mockups/lotto-bet/desktop.png`\n- **Mobile:** `.foxgit/mockups/lotto-bet/mobile.png`\n- ต้นฉบับ HTML อยู่ที่ `.foxgit/mockups/lotto-bet/index.html` เปิดดูได้\n\nAgain: `.foxgit/mockups/lotto-bet/desktop.png`.";
        assert_eq!(
            mentioned_files(text),
            [
                ".foxgit/mockups/lotto-bet/desktop.png",
                ".foxgit/mockups/lotto-bet/mobile.png",
                ".foxgit/mockups/lotto-bet/index.html",
            ]
        );
        // Markdown images and links (spaces inside <…>), bare paths with punctuation after them
        assert_eq!(
            mentioned_files(
                "![shot](docs/a.png \"the shot\") and [the page](<site/my page.html>). Saved to out/b.JPG. See (shots/c.webp)"
            ),
            ["docs/a.png", "site/my page.html", "out/b.JPG", "shots/c.webp"]
        );
        // addresses aren't files; file:// ones are; flags, line numbers, ./ and @ go
        assert_eq!(
            mentioned_files(
                "https://x.dev/a.png file:///tmp/shot.png --out=shots/d.svg index.html:12:4 ./e.pdf @f.gif"
            ),
            ["/tmp/shot.png", "shots/d.svg", "index.html", "e.pdf", "f.gif"]
        );
        // what can't be shown, or isn't a file name
        assert!(
            mentioned_files("Edited src/main.rs and README.md, e.g. .png files ${name}.png")
                .is_empty()
        );
    }

    #[test]
    fn task_messages_fold_into_a_card() {
        let text = "Work on ClickUp task CU-86a1: Show shipping fee on checkout\nClickUp task id: 86a1\nLink: https://app.clickup.com/t/86a1\nStatus: in progress · Priority: high · List: Sprint 24\n\n## Description\nFree over 1000.";
        assert_eq!(
            task_card(text),
            Some(TaskCard {
                key: "CU-86a1".into(),
                name: "Show shipping fee on checkout".into(),
                facts: "Status: in progress · Priority: high · List: Sprint 24".into(),
                url: "https://app.clickup.com/t/86a1".into(),
            })
        );
        assert_eq!(task_card("Fix the login loop"), None);
        assert_eq!(
            task_card("Work on ClickUp task #9: X").map(|c| (c.key, c.facts)),
            Some(("#9".into(), String::new()))
        );
    }

    #[test]
    fn failing_checks_become_a_message() {
        let c = |name: &str, url: Option<&str>| CheckBrief {
            name: name.into(),
            light: CheckLight::Failed,
            url: url.map(String::from),
        };
        let (a, b) = (
            c("test (ubuntu)", Some("https://gh/run/1")),
            c("lint", None),
        );
        let t = fix_checks_text("agent/fix-cart", &[&a, &b]);
        assert!(t.starts_with(
            "CI failed on agent/fix-cart:\n- test (ubuntu) (https://gh/run/1)\n- lint\n"
        ));
        assert!(t.contains("--log-failed"));
    }

    #[test]
    fn hash_finds_tasks_by_key_or_name() {
        let pick = |key: &str, name: &str| TaskPick {
            key: key.into(),
            name: name.into(),
            detail: String::new(),
            act: PickAct::ClickUp(key.into()),
        };
        let picks = vec![
            pick("CU-91b2", "Coupon code field"),
            pick("#12", "Fix checkout crash"),
            pick("CU-12ab", "Wishlist button"),
        ];
        let keys = |q: &str| -> Vec<String> {
            task_hits(&picks, q, 10)
                .iter()
                .map(|t| t.key.clone())
                .collect()
        };
        assert_eq!(keys("").len(), 3);
        assert_eq!(keys("coupon"), vec!["CU-91b2"]);
        // a key that starts with it comes first: "#12" before "CU-12ab"
        assert_eq!(keys("12"), vec!["#12", "CU-12ab"]);
        assert_eq!(task_hits(&picks, "", 2).len(), 2);
        // `#` is only a menu at a word's start and without spaces after it
        assert_eq!(trailing("do #cou", '#'), Some("cou"));
        assert_eq!(trailing("issue#12", '#'), None);
        assert_eq!(trailing("#12 and more", '#'), None);
    }

    fn line(role: Role, text: &str) -> Line {
        Line::new(role, text.into())
    }

    #[test]
    fn tool_lines_are_read_whatever_agent_wrote_them() {
        assert_eq!(tool("Edit src/a.rs"), Tool::Edit("src/a.rs".into()));
        assert_eq!(tool("Write docs/x.md"), Tool::Edit("docs/x.md".into()));
        assert_eq!(tool("Read src/a.rs"), Tool::Read("src/a.rs".into()));
        assert_eq!(tool("$ cargo test"), Tool::Run("cargo test".into()));
        assert_eq!(tool("Run cargo test"), Tool::Run("cargo test".into()));
        assert_eq!(tool("Grep fn main"), Tool::Search("fn main".into()));
        assert_eq!(
            tool("Search \u{201C}rust egui\u{201D}"),
            Tool::Search("rust egui".into())
        );
        assert_eq!(tool("Update the plan"), Tool::Plan);
        assert_eq!(
            tool("Sub-agent: find usages"),
            Tool::Agent("find usages".into())
        );
        assert_eq!(tool("run_shell_command: ls"), Tool::Run("ls".into()));
        assert_eq!(tool("write_file: a.txt"), Tool::Edit("a.txt".into()));
        assert_eq!(tool("TodoRead"), Tool::Other("TodoRead".into()));
    }

    #[test]
    fn tool_calls_in_a_row_become_one_activity() {
        let log = vec![
            line(Role::You, "Add pagination"),
            line(Role::Tool, "Read src/orders.rs"),
            line(Role::Tool, "Read src/routes.rs"),
            line(Role::Tool, "Edit src/orders.rs"),
            line(Role::Tool, "Edit src/orders.rs"),
            line(Role::Info, "Tool error: no such file"),
            line(Role::Tool, "$ cargo test"),
            line(Role::Agent, "Added Page parsing."),
            line(Role::Info, "Tool error: not part of an activity"),
            line(Role::Tool, "Grep Page"),
        ];
        let r = rows(&log);
        assert_eq!(r.len(), 5);
        assert_eq!(r[0], Row::Line(0));
        let Row::Activity(a) = &r[1] else {
            panic!("{r:?}")
        };
        assert_eq!(a.first, 1);
        assert_eq!(a.lines, vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(a.calls, 5);
        assert_eq!(a.errors, 1);
        assert_eq!(a.reads, ["src/orders.rs", "src/routes.rs"]);
        assert_eq!(a.edits, ["src/orders.rs"], "each file once");
        assert_eq!(a.runs, ["cargo test"]);
        assert_eq!(r[2], Row::Line(7));
        assert_eq!(r[3], Row::Line(8), "an error after words stays a line");
        let Row::Activity(b) = &r[4] else { panic!() };
        assert_eq!((b.first, b.calls), (9, 1));
        assert_eq!(b.searches, ["Page"]);
        assert_eq!(r[4].first(), 9);
        assert!(rows(&[]).is_empty());
    }

    #[test]
    fn turn_summary_text_and_files() {
        let log = vec![
            line(Role::You, "one"),
            line(Role::Tool, "Edit a.rs"),
            line(Role::You, "two"),
            line(Role::Tool, "Edit b.rs"),
            line(Role::Tool, "Write c.rs"),
            line(Role::Tool, "Edit b.rs"),
            line(Role::Tool, "Read d.rs"),
        ];
        let from = turn_start(&log).unwrap();
        assert_eq!(from, 2);
        assert_eq!(turn_files(&log, from), ["b.rs", "c.rs"]);
        let mut s = TurnStats {
            files: 2,
            secs: 72,
            cost: 0.18,
            ..Default::default()
        };
        assert_eq!(s.text(), "Turn done · 2 files · 1m 12s · $0.18");
        s.tests = Some(Tests {
            ok: true,
            passed: Some(41),
        });
        assert_eq!(
            s.text(),
            "Turn done · 2 files · tests ✓ 41 passed · 1m 12s · $0.18"
        );
        let f = TurnStats {
            outcome: Outcome::Failed,
            files: 1,
            secs: 5,
            tests: Some(Tests {
                ok: false,
                passed: None,
            }),
            ..Default::default()
        };
        assert_eq!(f.text(), "Turn failed · 1 file · tests ✗ failed · 5s");
        assert_eq!(duration(3725), "1h 02m");
        assert_eq!(clock(133), "2:13");
        // saved and read back; a card from a newer version with fields we don't know still loads
        let json = serde_json::to_string(&Meta::Turn(s.clone())).unwrap();
        assert_eq!(serde_json::from_str::<Meta>(&json).unwrap(), Meta::Turn(s));
        let old: TurnStats = serde_json::from_str(r#"{"secs":3,"later":1}"#).unwrap();
        assert_eq!(old.secs, 3);
    }

    #[test]
    fn test_counts_from_common_runners() {
        let cargo = "running 3 tests\ntest result: ok. 3 passed; 0 failed; 0 ignored\n\n\
                     running 38 tests\ntest result: ok. 38 passed; 0 failed\n\
                     Doc-tests x\ntest result: ok. 0 passed; 0 failed";
        assert_eq!(tests_passed(cargo), Some(41));
        let jest = "Test Suites: 2 passed, 2 total\nTests:       10 passed, 10 total\nTime: 1s";
        assert_eq!(tests_passed(jest), Some(10));
        let vitest = " Test Files  2 passed (2)\n      Tests  12 passed (12)\n";
        assert_eq!(tests_passed(vitest), Some(12));
        assert_eq!(tests_passed("===== 7 passed in 0.12s ====="), Some(7));
        assert_eq!(tests_passed("ok  \tshop\t0.01s"), None);
    }

    #[test]
    fn header_button_follows_the_state() {
        assert_eq!(primary(true, Group::Working), Primary::Stop);
        assert_eq!(primary(true, Group::Ready), Primary::Stop, "running wins");
        assert_eq!(primary(false, Group::Ready), Primary::Review);
        assert_eq!(primary(false, Group::NeedsYou), Primary::Answer);
        // busy in its own terminal / testing: nothing to stop from here
        assert_eq!(primary(false, Group::Working), Primary::None);
        assert_eq!(primary(false, Group::Idle), Primary::None);
        assert_eq!(primary(false, Group::Done), Primary::None);
    }

    #[test]
    fn status_pill_texts() {
        let d = Doing::default();
        let running = Doing {
            secs: Some(133),
            ..d
        };
        assert_eq!(
            status(Group::Working, Status::Running, running),
            ("● Working 2:13".to_string(), Tone::Working)
        );
        assert_eq!(status(Group::NeedsYou, Status::Idle, d).0, "Needs you");
        assert_eq!(
            status(Group::NeedsYou, Status::Failed, d),
            ("Failed".to_string(), Tone::Failed)
        );
        assert_eq!(status(Group::Ready, Status::Idle, d).0, "Ready for review");
        assert_eq!(status(Group::Idle, Status::Idle, d).0, "Idle");
        assert_eq!(status(Group::Idle, Status::Stopped, d).0, "Stopped");
        assert_eq!(status(Group::Done, Status::Merged, d).0, "Merged");
        let testing = Doing { testing: true, ..d };
        assert_eq!(
            status(Group::Working, Status::Idle, testing).1,
            Tone::Working
        );
    }

    #[test]
    fn live_line_follows_the_latest_tool_call() {
        let mut log = vec![
            line(Role::You, "first"),
            line(Role::Tool, "Edit old.rs"),
            line(Role::You, "now tests"),
        ];
        assert_eq!(live(&log).text(), "thinking…");
        log.push(line(Role::Tool, "Read src/orders.rs"));
        assert_eq!(live(&log).text(), "reading src/orders.rs");
        log.push(line(Role::Tool, "Edit tests/orders.rs"));
        let l = live(&log);
        assert_eq!(l.text(), "editing tests/orders.rs");
        assert_eq!(l.editing.as_deref(), Some("tests/orders.rs"));
        log.push(line(Role::Info, "some note"));
        assert_eq!(live(&log).verb, "editing", "notes don't count");
        log.push(line(Role::Tool, "$ cargo test --all"));
        assert_eq!(live(&log).text(), "running cargo test --all");
        log.push(line(Role::Agent, "All green"));
        assert_eq!(live(&log).text(), "writing…");
        assert_eq!(live(&[]).verb, "thinking…");
    }

    #[test]
    fn meta_lines_of_your_messages() {
        let mut l = line(Role::You, "Now write tests");
        assert_eq!(via(&l), None);
        l.meta = Some(Meta::Via("step 2 of 4 · sent automatically".into()));
        assert_eq!(via(&l).unwrap(), "step 2 of 4 · sent automatically");
        let cu = line(
            Role::You,
            "Work on ClickUp task CU-1: Login\nClickUp task id: 86a\n…",
        );
        assert_eq!(via(&cu).unwrap(), "from ClickUp");
        let rv = line(Role::You, "Review comments on your changes — please …");
        assert_eq!(via(&rv).unwrap(), "review comments");
        assert_eq!(
            split_queued("Fix it\n(queued — sent when the agent finishes this step)"),
            (
                "Fix it",
                Some("queued — sent when the agent finishes this step")
            )
        );
        assert_eq!(split_queued("plain (text)"), ("plain (text)", None));
    }

    #[test]
    fn composer_mentions_and_menus() {
        let att = vec!["src/orders.rs".to_string(), "docs/my file.md".to_string()];
        assert_eq!(
            message("  Cover pagination ", &att),
            "Cover pagination\n\n@src/orders.rs @\"docs/my file.md\""
        );
        assert_eq!(message("just text", &[]), "just text");
        assert_eq!(message("", &att[..1]), "@src/orders.rs");
        assert_eq!(trailing("fix @ord", '@'), Some("ord"));
        assert_eq!(trailing("@", '@'), Some(""));
        assert_eq!(trailing("mail a@b", '@'), None);
        assert_eq!(trailing("@src/a.rs done", '@'), None);
        assert_eq!(trailing("/pla", '/'), Some("pla"));
        assert_eq!(trailing("see src/", '/'), None);
        assert_eq!(trailing("/usr/bin", '/'), None);
        assert_eq!(trailing("hello\n/", '/'), Some(""));
        let sn = crate::prompts::builtin();
        let hits = snippet_hits(&sn, "runfix");
        assert_eq!(hits[0].name, "Run & fix tests");
        assert!(snippet_hits(&sn, "").len() == sn.len());
        let files: Vec<String> = [
            "src/orders.rs",
            "tests/orders.rs",
            "src/word.rs",
            "README.md",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            file_hits(&files, "ord", 5),
            ["src/orders.rs", "tests/orders.rs", "src/word.rs"]
        );
        assert_eq!(file_hits(&files, "", 2).len(), 2);
    }

    #[test]
    fn a_turn_that_failed_on_sign_in_waits_for_it() {
        let you = |t: &str| Line::new(Role::You, t.into());
        let mut card = Line::new(Role::Error, "Not logged in · Please run /login".into());
        card.meta = Some(Meta::SignIn);
        let mut log = vec![you("fix the bug"), card];
        assert_eq!(sign_in_pending(&log), Some((1, "fix the bug".to_string())));
        // `/login` typed after it doesn't count as a new message
        log.push(you("/login"));
        assert_eq!(sign_in_pending(&log), Some((1, "fix the bug".to_string())));
        // sent again: no longer waiting
        log.push(you("fix the bug"));
        assert_eq!(sign_in_pending(&log), None);
        assert_eq!(sign_in_pending(&[you("hi")]), None);
    }

    #[test]
    fn older_chats_get_their_sign_in_card() {
        let failed = || {
            let s = TurnStats {
                outcome: Outcome::Failed,
                files: 0,
                secs: 67,
                cost: 0.0,
                tests: None,
            };
            let mut l = Line::new(Role::Info, s.text());
            l.meta = Some(Meta::Turn(s));
            l
        };
        // the chat from the screenshot: saved by 0.6.4
        let mut log = vec![
            Line::new(Role::You, "ทำ livechat แบบ askmepagev2 เสร็จหรือยัง".into()),
            Line::new(Role::Agent, "Not logged in · Please run /login".into()),
            failed(),
            Line::new(Role::You, "/login".into()),
            Line::new(
                Role::Agent,
                "/login isn't available in this environment.".into(),
            ),
        ];
        upgrade_sign_in_lines(&mut log);
        assert_eq!(log[1].role, Role::Error);
        assert!(matches!(log[1].meta, Some(Meta::SignIn)));
        assert_eq!(
            sign_in_pending(&log),
            Some((1, "ทำ livechat แบบ askmepagev2 เสร็จหรือยัง".to_string()))
        );
        // an answer that only mentions logging in, in a turn that went well, stays an answer
        let mut ok = vec![
            Line::new(
                Role::Agent,
                "Users must log in first; please log in via /auth".into(),
            ),
            Line::new(Role::Info, "Turn done".into()),
        ];
        upgrade_sign_in_lines(&mut ok);
        assert_eq!(ok[0].role, Role::Agent);
    }
}
