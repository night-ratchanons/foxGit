//! Agent usage, cost and plan limits.
//!
//! - **Per turn**: tokens (input / output / cache read / cache write) and cost from the
//!   agents' own result events (`Ev::Usage` in agents.rs) — kept per chat and in a small
//!   ledger file (`<app data>/usage.jsonl`) for the Usage window: today / 7 / 30 days, per
//!   repository, agent and model.
//! - **Plan limits**, read-only from local files (no network, no credentials):
//!   - Claude Code: exact percentages from the `rate_limit_event` lines its stream-json prints
//!     during FoxLayers's own chats (remembered until the window resets), and an *estimate* from
//!     its session logs `<config>/projects/**/*.jsonl`: tokens, messages and API-equivalent
//!     cost in the current 5-hour block (ccusage-style blocks) and the last 7 days.
//!   - Codex: exact percentages from the `token_count` events of
//!     `<CODEX_HOME>/sessions/**/*.jsonl` (`rate_limits.primary / secondary`: `used_percent`,
//!     `window_minutes`, `resets_at`).
//!
//! The logs are read on a background thread, incrementally (file offsets are remembered),
//! every minute and after each agent turn.

use crate::theme::{self, pal};
use eframe::egui;
use egui::RichText;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HOUR: i64 = 3600;
const BLOCK: i64 = 5 * HOUR;
const DAY: i64 = 24 * HOUR;
/// How far back the Claude logs are read (weekly totals + the current block).
const LOG_DAYS: i64 = 8;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------
// Tokens, turns, ledger
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
}

impl Tokens {
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// "12.3k in · 4.5k out · 1.2M cached"
    pub fn describe(&self) -> String {
        let mut s = format!("{} in · {} out", short(self.input), short(self.output));
        let cached = self.cache_read + self.cache_write;
        if cached > 0 {
            s.push_str(&format!(" · {} cache", short(cached)));
        }
        s
    }
}

/// 1234 → "1.2k", 1_234_567 → "1.2M".
pub fn short(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}B", n as f64 / 1e9),
    }
}

/// One agent turn's usage, from its result event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub model: String,
    pub tokens: Tokens,
    /// Dollars, when the agent reports them (Claude Code: `total_cost_usd`).
    pub cost: Option<f64>,
}

/// A turn in the ledger.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub at: i64,
    pub repo: String,
    pub agent: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub tokens: Tokens,
    #[serde(default)]
    pub cost: f64,
}

struct Ledger {
    path: Option<PathBuf>,
    records: Vec<Record>,
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);
/// Ledger entries are kept this long.
const KEEP_DAYS: i64 = 90;

fn ledger_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None; // tests never touch the real file
    }
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("usage.jsonl"))
}

fn with_ledger<R>(f: impl FnOnce(&mut Ledger) -> R) -> R {
    let mut g = LEDGER.lock().unwrap_or_else(|e| e.into_inner());
    let l = g.get_or_insert_with(|| {
        let path = ledger_path();
        let cutoff = now() - KEEP_DAYS * DAY;
        let mut records: Vec<Record> = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| {
                t.lines()
                    .filter_map(|l| serde_json::from_str::<Record>(l).ok())
                    .filter(|r| r.at >= cutoff)
                    .collect()
            })
            .unwrap_or_default();
        records.sort_by_key(|r| r.at);
        // rewrite without the old lines now and then
        if let Some(p) = &path {
            if records.len() > 200 {
                let text: String = records
                    .iter()
                    .filter_map(|r| serde_json::to_string(r).ok())
                    .map(|l| l + "\n")
                    .collect();
                let _ = std::fs::write(p, text);
            }
        }
        Ledger { path, records }
    });
    f(l)
}

/// Remember a finished turn (chat, review …).
pub fn record(r: Record) {
    if r.tokens.is_empty() && r.cost <= 0.0 {
        return;
    }
    with_ledger(|l| {
        if let Some(p) = &l.path {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let (Ok(mut f), Ok(line)) = (
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p),
                serde_json::to_string(&r),
            ) {
                use std::io::Write;
                let _ = writeln!(f, "{line}");
            }
        }
        l.records.push(r);
    });
}

pub fn records() -> Vec<Record> {
    with_ledger(|l| l.records.clone())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agg {
    pub tokens: Tokens,
    pub cost: f64,
    pub turns: usize,
}

impl Agg {
    fn add(&mut self, t: &Tokens, cost: f64) {
        self.tokens.add(t);
        self.cost += cost;
        self.turns += 1;
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub total: Agg,
    pub by_repo: Vec<(String, Agg)>,
    pub by_agent: Vec<(String, Agg)>,
    pub by_model: Vec<(String, Agg)>,
}

/// Totals of the ledger since a time, grouped three ways (biggest first).
pub fn summarize(records: &[Record], since: i64) -> Summary {
    let mut s = Summary::default();
    let mut repo: HashMap<String, Agg> = HashMap::new();
    let mut agent: HashMap<String, Agg> = HashMap::new();
    let mut model: HashMap<String, Agg> = HashMap::new();
    for r in records.iter().filter(|r| r.at >= since) {
        s.total.add(&r.tokens, r.cost);
        let name = Path::new(&r.repo)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| r.repo.clone());
        repo.entry(name).or_default().add(&r.tokens, r.cost);
        agent
            .entry(r.agent.clone())
            .or_default()
            .add(&r.tokens, r.cost);
        let m = if r.model.is_empty() {
            "default".to_string()
        } else {
            r.model.clone()
        };
        model.entry(m).or_default().add(&r.tokens, r.cost);
    }
    let sorted = |m: HashMap<String, Agg>| {
        let mut v: Vec<(String, Agg)> = m.into_iter().collect();
        v.sort_by(|a, b| {
            b.1.cost
                .partial_cmp(&a.1.cost)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.1.tokens.total().cmp(&a.1.tokens.total()))
                .then(a.0.cmp(&b.0))
        });
        v
    };
    s.by_repo = sorted(repo);
    s.by_agent = sorted(agent);
    s.by_model = sorted(model);
    s
}

// ---------------------------------------------------------------------------
// Prices (API-equivalent estimate for Claude logs)
// ---------------------------------------------------------------------------

/// Dollars per million tokens: (input, output, cache read). Cache writes cost 1.25× input.
pub fn claude_price(model: &str) -> (f64, f64, f64) {
    let m = model.to_lowercase();
    let has = |s: &str| m.contains(s);
    if has("fable-5-2") || has("mythos-5-2") {
        (8.0, 40.0, 0.20)
    } else if has("fable") || has("mythos") {
        (10.0, 50.0, 1.0)
    } else if has("opus-5-5") {
        (4.0, 20.0, 0.20)
    } else if has("opus-4-1") || has("opus-4-0") || has("opus-4-2") || m.contains("claude-3-opus") {
        (15.0, 75.0, 1.5)
    } else if has("opus") {
        (5.0, 25.0, 0.5)
    } else if has("sonnet-5-5") {
        (2.0, 10.0, 0.10)
    } else if has("sonnet-5") {
        (2.0, 10.0, 0.20)
    } else if has("haiku-5-5") {
        (0.10, 0.50, 0.01)
    } else if has("haiku-4") {
        (1.0, 5.0, 0.10)
    } else if has("haiku") {
        (0.80, 4.0, 0.08)
    } else {
        (3.0, 15.0, 0.30) // Sonnet 4.x and anything unknown
    }
}

pub fn claude_cost(model: &str, t: &Tokens) -> f64 {
    let (i, o, r) = claude_price(model);
    (t.input as f64 * i
        + t.output as f64 * o
        + t.cache_read as f64 * r
        + t.cache_write as f64 * i * 1.25)
        / 1e6
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// One limit window: "5h" 62 % used, resets at …
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub label: String,
    /// Percent used, 0–100.
    pub used: f32,
    /// Unix seconds.
    #[serde(default)]
    pub resets_at: Option<i64>,
}

impl Window {
    /// Still meaningful: not reset since it was read.
    pub fn current(&self, now: i64) -> bool {
        self.resets_at.is_none_or(|r| r > now)
    }
}

pub fn parse_ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|d| d.timestamp())
}

fn hash_str(parts: &[&str]) -> u64 {
    parts.iter().fold(0xcbf29ce484222325u64, |h, p| {
        p.bytes()
            .chain(std::iter::once(0))
            .fold(h, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    })
}

#[derive(Deserialize)]
struct LogUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

#[derive(Deserialize)]
struct LogMsg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<LogUsage>,
}

#[derive(Deserialize)]
struct LogLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<LogMsg>,
}

/// An assistant message of a Claude Code session log: (dedupe key, time, model, tokens).
/// Claude Code writes one line per content block with the same usage, so the key
/// (message id + request id) lets the caller count each message once, like ccusage.
pub fn claude_log_line(line: &str) -> Option<(u64, i64, String, Tokens)> {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
        return None;
    }
    let v: LogLine = serde_json::from_str(line).ok()?;
    if v.kind.as_deref() != Some("assistant") {
        return None;
    }
    let m = v.message?;
    let u = m.usage?;
    let at = parse_ts(v.timestamp.as_deref()?)?;
    let model = m.model.unwrap_or_default();
    if model == "<synthetic>" {
        return None;
    }
    let key = match (&m.id, &v.request_id) {
        (None, None) => hash_str(&[line]),
        (a, b) => hash_str(&[a.as_deref().unwrap_or(""), b.as_deref().unwrap_or("")]),
    };
    let t = Tokens {
        input: u.input_tokens,
        output: u.output_tokens,
        cache_read: u.cache_read_input_tokens,
        cache_write: u.cache_creation_input_tokens,
    };
    Some((key, at, model, t))
}

/// Codex limits from a `token_count` event of a session log.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexLimits {
    pub at: i64,
    pub limit_id: String,
    pub plan: Option<String>,
    pub windows: Vec<Window>,
}

fn window_label(minutes: i64) -> String {
    match minutes {
        300 => "5h".into(),
        10080 => "week".into(),
        m if m % 1440 == 0 => format!("{}d", m / 1440),
        m if m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

pub fn codex_log_line(line: &str) -> Option<CodexLimits> {
    if !line.contains("token_count") || !line.contains("rate_limits") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let p = &v["payload"];
    if p["type"] != "token_count" {
        return None;
    }
    let rl = &p["rate_limits"];
    if !rl.is_object() {
        return None;
    }
    let at = v["timestamp"].as_str().and_then(parse_ts).unwrap_or(0);
    let mut windows = Vec::new();
    for k in ["primary", "secondary"] {
        let w = &rl[k];
        let Some(used) = w["used_percent"].as_f64() else {
            continue;
        };
        let minutes = w["window_minutes"].as_i64().unwrap_or(0);
        let resets_at = w["resets_at"].as_i64().or_else(|| {
            w["resets_in_seconds"]
                .as_i64()
                .filter(|_| at > 0)
                .map(|s| at + s)
        });
        windows.push(Window {
            label: window_label(minutes),
            used: used as f32,
            resets_at,
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(CodexLimits {
        at,
        limit_id: rl["limit_id"].as_str().unwrap_or("codex").to_string(),
        plan: rl["plan_type"].as_str().map(String::from),
        windows,
    })
}

/// Claude Code stream-json `rate_limit_event` → a limit window.
pub fn claude_rate_limit(v: &serde_json::Value) -> Option<Window> {
    if v["type"] != "rate_limit_event" {
        return None;
    }
    let i = &v["rate_limit_info"];
    let label = match i["rateLimitType"].as_str()? {
        "five_hour" => "5h",
        "seven_day" => "week",
        "seven_day_opus" => "Opus week",
        "seven_day_sonnet" => "Sonnet week",
        "overage" => "extra usage",
        other => other,
    }
    .to_string();
    let used = match i["utilization"].as_f64() {
        // a fraction (0.62) — older builds may send a percent
        Some(u) if u <= 1.0 => u * 100.0,
        Some(u) => u,
        None => match i["status"].as_str() {
            Some("rejected") => 100.0,
            _ => return None,
        },
    };
    let resets_at = i["resetsAt"].as_i64().or_else(|| {
        i["resetsAt"]
            .as_f64()
            .map(|f| f as i64)
            .or_else(|| i["resetsAt"].as_str().and_then(parse_ts))
    });
    Some(Window {
        label,
        used: used.clamp(0.0, 100.0) as f32,
        resets_at,
    })
}

/// Usage of one Claude Code turn from its `result` line.
pub fn claude_turn(v: &serde_json::Value) -> Option<Turn> {
    let u = &v["usage"];
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let tokens = Tokens {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
    };
    // the model that cost the most this turn
    let model = v["modelUsage"]
        .as_object()
        .and_then(|m| {
            m.iter()
                .max_by(|a, b| {
                    let c = |x: &serde_json::Value| x["costUSD"].as_f64().unwrap_or(0.0);
                    c(a.1)
                        .partial_cmp(&c(b.1))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(k, _)| k.clone())
        })
        .unwrap_or_default();
    Some(Turn {
        model,
        tokens,
        cost: v["total_cost_usd"].as_f64(),
    })
}

/// Usage of one Codex `exec --json` turn (`turn.completed`). Codex counts cached input inside
/// `input_tokens`; here it's split out.
pub fn codex_turn(v: &serde_json::Value) -> Option<Turn> {
    let u = &v["usage"];
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cached = n("cached_input_tokens");
    Some(Turn {
        model: String::new(),
        tokens: Tokens {
            input: n("input_tokens").saturating_sub(cached),
            output: n("output_tokens"),
            cache_read: cached,
            cache_write: 0,
        },
        cost: None,
    })
}

// ---------------------------------------------------------------------------
// Claude Code logs → 5-hour blocks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bucket {
    pub tokens: Tokens,
    pub cost: f64,
    pub messages: usize,
}

impl Bucket {
    fn add(&mut self, o: &Bucket) {
        self.tokens.add(&o.tokens);
        self.cost += o.cost;
        self.messages += o.messages;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub start: i64,
    pub end: i64,
    pub last: i64,
    pub use_: Bucket,
}

/// ccusage-style 5-hour blocks over per-minute buckets: a block starts at the hour of its
/// first message and lasts five hours; a gap of five hours also starts a new one.
pub fn blocks(minutes: &BTreeMap<i64, Bucket>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for (&t, b) in minutes {
        let new = match out.last() {
            None => true,
            Some(cur) => t >= cur.end || t - cur.last >= BLOCK,
        };
        if new {
            let start = t - t.rem_euclid(HOUR);
            out.push(Block {
                start,
                end: start + BLOCK,
                last: t,
                use_: Bucket::default(),
            });
        }
        let cur = out.last_mut().expect("just pushed");
        cur.last = t;
        cur.use_.add(b);
    }
    out
}

/// The block still running at `now`.
pub fn active_block(minutes: &BTreeMap<i64, Bucket>, now: i64) -> Option<Block> {
    blocks(minutes)
        .pop()
        .filter(|b| now < b.end && now - b.last < BLOCK)
}

pub fn sum_since(minutes: &BTreeMap<i64, Bucket>, since: i64) -> Bucket {
    let mut b = Bucket::default();
    for (_, x) in minutes.range(since..) {
        b.add(x);
    }
    b
}

/// The Claude Code logs of one config folder, read incrementally.
#[derive(Default)]
struct ClaudeScan {
    offsets: HashMap<PathBuf, u64>,
    seen: HashSet<u64>,
    minutes: BTreeMap<i64, Bucket>,
}

impl ClaudeScan {
    fn scan(&mut self, dir: &Path, now: i64) {
        let cutoff = now - LOG_DAYS * DAY;
        let mut files = Vec::new();
        jsonl_files(&dir.join("projects"), cutoff, &mut files, 0);
        for (path, _) in files {
            let start = self.offsets.get(&path).copied().unwrap_or(0);
            let (end, text) = read_from(&path, start);
            self.offsets.insert(path, end);
            for line in text.lines() {
                let Some((key, at, model, t)) = claude_log_line(line) else {
                    continue;
                };
                if at < cutoff || !self.seen.insert(key) {
                    continue;
                }
                let b = self.minutes.entry(at - at.rem_euclid(60)).or_default();
                b.tokens.add(&t);
                b.cost += claude_cost(&model, &t);
                b.messages += 1;
            }
        }
        // forget what's too old to matter
        self.minutes = self.minutes.split_off(&cutoff);
        if self.seen.len() > 2_000_000 {
            self.seen.clear();
        }
    }
}

/// Read a file from `start` up to its last complete line: (new offset, text).
fn read_from(path: &Path, start: u64) -> (u64, String) {
    let Ok(mut f) = std::fs::File::open(path) else {
        return (start, String::new());
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = if len < start { 0 } else { start }; // truncated / replaced
    if f.seek(SeekFrom::Start(start)).is_err() {
        return (start, String::new());
    }
    let mut buf = Vec::new();
    let _ = f.take(len - start).read_to_end(&mut buf);
    let complete = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    buf.truncate(complete);
    (
        start + complete as u64,
        String::from_utf8_lossy(&buf).into_owned(),
    )
}

/// `*.jsonl` files under `dir` modified after `since` (with their modification time).
fn jsonl_files(dir: &Path, since: i64, out: &mut Vec<(PathBuf, i64)>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() && depth < 6 {
            jsonl_files(&p, since, out, depth + 1);
        } else if ft.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if mtime >= since {
                out.push((p, mtime));
            }
        }
    }
}

/// The newest Codex limits under `<CODEX_HOME>/sessions`: files newest first, each read
/// backwards from its end, stopping once older files can't hold anything newer.
fn codex_latest(dir: &Path, now: i64) -> Vec<CodexLimits> {
    let mut files = Vec::new();
    jsonl_files(&dir.join("sessions"), now - 8 * DAY, &mut files, 0);
    files.sort_by_key(|(_, m)| std::cmp::Reverse(*m));
    let mut best: HashMap<String, CodexLimits> = HashMap::new();
    for (path, mtime) in files.iter().take(60) {
        let newest = best.values().map(|l| l.at).max().unwrap_or(0);
        if *mtime < newest {
            break;
        }
        if let Some(l) = last_in_file(path, codex_log_line) {
            let keep = best.get(&l.limit_id).is_none_or(|b| b.at < l.at);
            if keep {
                best.insert(l.limit_id.clone(), l);
            }
        }
    }
    let mut v: Vec<CodexLimits> = best.into_values().collect();
    // the general "codex" limit first
    v.sort_by_key(|l| (l.limit_id != "codex", l.limit_id.clone()));
    v
}

/// The last line of a file that `f` accepts, reading at most a few MB from the end.
fn last_in_file<T>(path: &Path, f: impl Fn(&str) -> Option<T>) -> Option<T> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut end = len;
    let mut carry: Vec<u8> = Vec::new();
    let chunk = 256 * 1024u64;
    while end > 0 && len - end < 6 * 1024 * 1024 {
        let start = end.saturating_sub(chunk);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = vec![0u8; (end - start) as usize];
        file.read_exact(&mut buf).ok()?;
        buf.extend_from_slice(&carry);
        // the first (partial) line goes on to the next chunk
        let cut = if start == 0 {
            0
        } else {
            buf.iter()
                .position(|b| *b == b'\n')
                .map_or(buf.len(), |i| i + 1)
        };
        carry = buf[..cut].to_vec();
        let text = String::from_utf8_lossy(&buf[cut..]);
        for line in text.lines().rev() {
            if let Some(x) = f(line) {
                return Some(x);
            }
        }
        end = start;
    }
    None
}

// ---------------------------------------------------------------------------
// Sources, exact Claude limits from FoxLayers's chats
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Claude,
    Codex,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Claude => "Claude Code",
            Family::Codex => "Codex",
        }
    }
}

/// A config folder whose usage is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub fam: Family,
    /// None = the default config of the CLI.
    pub profile: Option<String>,
    pub dir: PathBuf,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Default folders plus each agent profile's folder.
pub fn sources(profiles: &[crate::prompts::Profile]) -> Vec<Source> {
    use crate::agents::AgentKind;
    let mut v = Vec::new();
    let h = home();
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| h.join(".claude"));
    v.push(Source {
        fam: Family::Claude,
        profile: None,
        dir: claude,
    });
    // other places Claude Code keeps logs (FoxLayers started with CLAUDE_CONFIG_DIR set, or
    // the XDG folder), unless they're the same folder
    let same = |a: &Path, b: &Path| {
        let c = |p: &Path| p.join("projects").canonicalize().ok();
        c(a).is_some() && c(a) == c(b)
    };
    for (dir, label) in [
        (h.join(".claude"), "~/.claude"),
        (h.join(".config").join("claude"), "~/.config/claude"),
    ] {
        if dir.join("projects").is_dir() && !v.iter().any(|s| s.dir == dir || same(&s.dir, &dir)) {
            v.push(Source {
                fam: Family::Claude,
                profile: Some(label.into()),
                dir,
            });
        }
    }
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| h.join(".codex"));
    v.push(Source {
        fam: Family::Codex,
        profile: None,
        dir: codex,
    });
    for p in profiles {
        let fam = match p.kind {
            AgentKind::Claude => Family::Claude,
            AgentKind::Codex => Family::Codex,
            _ => continue,
        };
        if v.iter().any(|s| s.dir == p.dir) {
            continue;
        }
        v.push(Source {
            fam,
            profile: Some(p.name.clone()),
            dir: p.dir.clone(),
        });
    }
    v
}

/// Limits Claude Code reported in FoxLayers's chats, per profile (None = default).
static CLAUDE_SEEN: Mutex<Option<HashMap<Option<String>, Vec<Window>>>> = Mutex::new(None);

fn seen_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("usage-limits.json"))
}

fn with_seen<R>(f: impl FnOnce(&mut HashMap<Option<String>, Vec<Window>>) -> R) -> R {
    let mut g = CLAUDE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(|| {
        seen_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<Vec<(Option<String>, Vec<Window>)>>(&t).ok())
            .map(|v| v.into_iter().collect())
            .unwrap_or_default()
    });
    f(m)
}

/// A chat's Claude Code run reported a limit window (`rate_limit_event`).
pub fn observe_claude(profile: Option<String>, w: Window) {
    let changed = with_seen(|m| {
        let list = m.entry(profile).or_default();
        match list.iter_mut().find(|x| x.label == w.label) {
            Some(x) if *x == w => false,
            Some(x) => {
                *x = w;
                true
            }
            None => {
                list.push(w);
                true
            }
        }
    });
    if changed {
        if let Some(p) = seen_path() {
            let v: Vec<(Option<String>, Vec<Window>)> =
                with_seen(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            if let Ok(t) = serde_json::to_string(&v) {
                let _ = std::fs::write(p, t);
            }
        }
    }
}

fn claude_seen(profile: &Option<String>) -> Vec<Window> {
    with_seen(|m| m.get(profile).cloned().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Snapshot
// ---------------------------------------------------------------------------

/// What one config folder shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub fam: Option<Family>,
    pub profile: Option<String>,
    pub dir: PathBuf,
    /// Exact windows (Codex logs, Claude's own reports).
    pub windows: Vec<Window>,
    /// Codex plan name.
    pub plan: Option<String>,
    /// Claude estimate: the running 5-hour block.
    pub block: Option<Block>,
    pub today: Bucket,
    pub week: Bucket,
    /// When the folder was last read.
    pub read_at: i64,
    /// The CLI's folder exists.
    pub found: bool,
}

impl Status {
    /// The window that binds first (highest use), still current.
    pub fn worst(&self, now: i64) -> Option<&Window> {
        self.windows
            .iter()
            .filter(|w| w.current(now))
            .max_by(|a, b| {
                a.used
                    .partial_cmp(&b.used)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    pub fn window(&self, label: &str, now: i64) -> Option<&Window> {
        self.windows
            .iter()
            .find(|w| w.label == label && w.current(now))
    }
}

enum Cmd {
    Sources(Vec<Source>),
    Refresh,
}

fn worker(rx: Receiver<Cmd>, tx: Sender<Vec<Status>>, ctx: egui::Context) {
    let mut sources: Vec<Source> = Vec::new();
    let mut claude: HashMap<PathBuf, ClaudeScan> = HashMap::new();
    // let the window come up first
    std::thread::sleep(Duration::from_secs(3));
    loop {
        // collect commands; a minute without any = refresh anyway
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(Cmd::Sources(s)) => sources = s,
            Ok(Cmd::Refresh) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(c) = rx.try_recv() {
            if let Cmd::Sources(s) = c {
                sources = s;
            }
        }
        let now = now();
        let mut out = Vec::new();
        for s in &sources {
            let mut st = Status {
                fam: Some(s.fam),
                profile: s.profile.clone(),
                dir: s.dir.clone(),
                read_at: now,
                ..Default::default()
            };
            match s.fam {
                Family::Claude => {
                    st.found = s.dir.join("projects").is_dir();
                    if st.found {
                        let scan = claude.entry(s.dir.clone()).or_default();
                        scan.scan(&s.dir, now);
                        st.block = active_block(&scan.minutes, now);
                        st.today = sum_since(&scan.minutes, now - DAY);
                        st.week = sum_since(&scan.minutes, now - 7 * DAY);
                    }
                    st.windows = claude_seen(&s.profile);
                }
                Family::Codex => {
                    st.found = s.dir.join("sessions").is_dir();
                    if st.found {
                        let all = codex_latest(&s.dir, now);
                        if let Some(first) = all.first() {
                            st.plan = first.plan.clone();
                            st.windows = first.windows.clone();
                        }
                        for extra in all.iter().skip(1) {
                            for w in &extra.windows {
                                st.windows.push(Window {
                                    label: format!("{} {}", extra.limit_id, w.label),
                                    ..w.clone()
                                });
                            }
                        }
                    }
                }
            }
            out.push(st);
        }
        claude.retain(|d, _| sources.iter().any(|s| &s.dir == d));
        if tx.send(out).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

static OPEN: AtomicBool = AtomicBool::new(false);

/// Ask for the Usage window (from anywhere: the board, a menu …).
pub fn request_open() {
    OPEN.store(true, Ordering::Relaxed);
}

/// The app's usage state: latest snapshot, the toolbar chip, the Usage window.
pub struct Usage {
    tx: Option<Sender<Cmd>>,
    rx: Option<Receiver<Vec<Status>>>,
    pub snap: Vec<Status>,
    pub open: bool,
    range: usize,
    sources: Vec<Source>,
    notified: HashSet<String>,
    /// Agent CLIs installed: (Claude, Codex), checked now and then.
    installed: Option<(Instant, bool, bool)>,
    last_refresh: Option<Instant>,
    /// When `sources` was last looked up, for which profiles.
    sources_at: Option<(String, Instant)>,
}

impl Default for Usage {
    fn default() -> Self {
        Usage {
            tx: None,
            rx: None,
            snap: Vec::new(),
            open: false,
            range: 1,
            sources: Vec::new(),
            notified: HashSet::new(),
            installed: None,
            last_refresh: None,
            sources_at: None,
        }
    }
}

impl Usage {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx_cmd) = channel();
        let (tx_snap, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || worker(rx_cmd, tx_snap, ctx));
        Usage {
            tx: Some(tx),
            rx: Some(rx),
            ..Default::default()
        }
    }

    /// Read the logs again soon (after an agent turn).
    pub fn refresh(&mut self) {
        // at most every few seconds
        if self
            .last_refresh
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.last_refresh = Some(Instant::now());
        if let Some(tx) = &self.tx {
            let _ = tx.send(Cmd::Refresh);
        }
    }

    /// New snapshots; returns notifications (title, text) for limits at 90 % and more.
    pub fn poll(&mut self, profiles: &[crate::prompts::Profile]) -> Vec<(String, String)> {
        // the folders to read: looked up again when the profiles change, or every 30 s
        let key = profiles
            .iter()
            .map(|p| format!("{:?}{}{}", p.kind, p.name, p.dir.display()))
            .collect::<Vec<_>>()
            .join("\n");
        let stale = self
            .sources_at
            .as_ref()
            .is_none_or(|(k, t)| *k != key || t.elapsed() > Duration::from_secs(30));
        if stale {
            self.sources_at = Some((key, Instant::now()));
            let src = sources(profiles);
            if src != self.sources {
                self.sources = src.clone();
                if let Some(tx) = &self.tx {
                    let _ = tx.send(Cmd::Sources(src));
                }
            }
        }
        if OPEN.swap(false, Ordering::Relaxed) {
            self.open = true;
        }
        if let Some(rx) = &self.rx {
            while let Ok(s) = rx.try_recv() {
                self.snap = s;
            }
        }
        // Claude windows reported by chats arrive between scans
        for st in &mut self.snap {
            if st.fam == Some(Family::Claude) {
                st.windows = claude_seen(&st.profile);
            }
        }
        let now = now();
        let mut out = Vec::new();
        for st in &self.snap {
            for w in st
                .windows
                .iter()
                .filter(|w| w.current(now) && w.used >= 90.0)
            {
                let key = format!("{:?}{:?}{}{:?}", st.fam, st.profile, w.label, w.resets_at);
                if self.notified.insert(key) {
                    out.push((
                        format!("{} limit almost used", who(st)),
                        format!(
                            "{}: {:.0}% of the {} limit used{}",
                            who(st),
                            w.used,
                            w.label,
                            w.resets_at
                                .map(|r| format!(" — resets {}", when(r, now)))
                                .unwrap_or_default()
                        ),
                    ));
                }
            }
        }
        out
    }

    fn installed(&mut self) -> (bool, bool) {
        let stale = self
            .installed
            .is_none_or(|(t, ..)| t.elapsed() > Duration::from_secs(30));
        if stale {
            use crate::agents::AgentKind;
            self.installed = Some((
                Instant::now(),
                AgentKind::Claude.find().is_some(),
                AgentKind::Codex.find().is_some(),
            ));
        }
        self.installed.map(|(_, a, b)| (a, b)).unwrap_or_default()
    }

    /// Chip parts: (text, percent for the colour).
    pub fn chip_parts(&mut self, wide: bool) -> Vec<(String, Option<f32>)> {
        let (has_claude, has_codex) = self.installed();
        let now = now();
        let mut parts = Vec::new();
        let default = |fam: Family| {
            self.snap
                .iter()
                .find(|s| s.fam == Some(fam) && s.profile.is_none())
        };
        if has_claude {
            if let Some(st) = default(Family::Claude) {
                if let Some(w) = st.window("5h", now).or_else(|| st.worst(now)) {
                    let mut t = format!("Claude {} · {:.0}%", w.label, w.used);
                    if let (true, Some(r)) = (wide, w.resets_at) {
                        t.push_str(&format!(" · resets {}", when(r, now)));
                    }
                    parts.push((t, Some(w.used)));
                } else if let Some(b) = &st.block {
                    let mut t = format!("Claude 5h · {} tok", short(b.use_.tokens.total()));
                    if wide {
                        t.push_str(&format!(" · resets {}", when(b.end, now)));
                    }
                    parts.push((t, None));
                }
            }
        }
        if has_codex {
            if let Some(w) = default(Family::Codex).and_then(|s| s.worst(now)) {
                let t = if wide {
                    format!("Codex {} · {:.0}%", w.label, w.used)
                } else {
                    format!("Codex {:.0}%", w.used)
                };
                parts.push((t, Some(w.used)));
            }
        }
        parts
    }

    /// Toolbar chip ("Claude 5h · 62% · resets 14:20 | Codex 41%"); click opens the window.
    pub fn chip(&mut self, ui: &mut egui::Ui) {
        // the rest of the toolbar's right side (account, settings, palette, log …) needs room
        const REST: f32 = 340.0;
        let fits = |ui: &egui::Ui, text: &str| {
            let w = ui
                .painter()
                .layout_no_wrap(
                    format!("◔ {text}"),
                    egui::TextStyle::Small.resolve(ui.style()),
                    egui::Color32::WHITE,
                )
                .size()
                .x
                + 24.0;
            ui.available_width() - REST >= w
        };
        let join = |parts: &[(String, Option<f32>)]| {
            parts
                .iter()
                .map(|x| x.0.clone())
                .collect::<Vec<_>>()
                .join("  │  ")
        };
        let mut parts = self.chip_parts(true);
        if parts.is_empty() {
            return;
        }
        if !fits(ui, &join(&parts)) {
            parts = self.chip_parts(false);
        }
        let p = pal(ui);
        let worst = parts.iter().filter_map(|x| x.1).fold(0.0f32, f32::max);
        let color = level_color(worst, p);
        // very narrow: the icon alone (the tooltip has it all)
        let text = if fits(ui, &join(&parts)) {
            join(&parts)
        } else if worst > 0.0 {
            format!("{worst:.0}%")
        } else {
            String::new()
        };
        let r = ui
            .add(
                egui::Button::new(RichText::new(format!("◔ {text}")).small().color(color))
                    .fill(theme::alpha(color, 0.10))
                    .stroke(egui::Stroke::new(1.0, theme::alpha(color, 0.35)))
                    .corner_radius(12.0)
                    .min_size(egui::vec2(0.0, 24.0)),
            )
            .on_hover_ui(|ui| self.details(ui, true));
        if r.clicked() {
            self.open = !self.open;
        }
    }

    /// Limits of every folder (chip tooltip and the window).
    fn details(&self, ui: &mut egui::Ui, compact: bool) {
        let p = pal(ui);
        let now = now();
        if self.snap.is_empty() {
            ui.label(RichText::new("Reading the agents' local usage files…").color(p.faint));
            return;
        }
        for st in &self.snap {
            if !st.found && st.windows.is_empty() {
                continue;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(who(st)).strong().color(p.text_strong));
                if let Some(plan) = &st.plan {
                    ui.label(RichText::new(format!("plan {plan}")).small().color(p.faint));
                }
                if !compact {
                    ui.label(
                        RichText::new(st.dir.display().to_string())
                            .small()
                            .color(p.faint),
                    );
                }
            });
            for w in &st.windows {
                limit_bar(ui, w, now, compact);
            }
            if st.fam == Some(Family::Claude) {
                match &st.block {
                    Some(b) => {
                        ui.label(
                            RichText::new(format!(
                                "Current 5-hour block (estimate from local logs): {} tokens · {} messages · ≈ ${:.2} at API prices · resets {}",
                                short(b.use_.tokens.total()),
                                b.use_.messages,
                                b.use_.cost,
                                when(b.end, now)
                            ))
                            .small()
                            .color(p.subtext),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new("No Claude Code activity in the last 5 hours.")
                                .small()
                                .color(p.faint),
                        );
                    }
                }
                if !compact || st.windows.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Last 7 days: {} tokens · {} messages · ≈ ${:.2} at API prices",
                            short(st.week.tokens.total()),
                            st.week.messages,
                            st.week.cost
                        ))
                        .small()
                        .color(p.faint),
                    );
                }
                if st.windows.is_empty() && !compact {
                    ui.label(
                        RichText::new("Exact percentages appear after a Claude Code chat runs in FoxLayers (Claude reports them while it works).")
                            .small()
                            .color(p.faint),
                    );
                }
            }
            if st.fam == Some(Family::Codex) && st.windows.is_empty() {
                ui.label(
                    RichText::new("No limits in the Codex logs of the last 8 days.")
                        .small()
                        .color(p.faint),
                );
            }
        }
        if compact {
            ui.add_space(4.0);
            ui.label(
                RichText::new("Click for usage per repository, agent and model")
                    .small()
                    .color(p.faint),
            );
        }
    }

    /// The Usage window: plan limits, then what FoxLayers's chats used.
    pub fn window(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = true;
        let records = records();
        egui::Window::new("Agent usage")
            .open(&mut open)
            .default_width(620.0)
            .default_height((ctx.content_rect().height() * 0.75).max(300.0))
            .default_pos(ctx.content_rect().center_top() + egui::vec2(-310.0, 80.0))
            .collapsible(false)
            .vscroll(true)
            .max_height((ctx.content_rect().height() - 140.0).max(300.0))
            .show(ctx, |ui| {
                let p = pal(ui);
                ui.label(RichText::new("PLAN LIMITS").small().strong().color(p.faint));
                ui.label(
                    RichText::new("Read from the agents' local files only — Codex session logs (exact), Claude Code's own reports during FoxLayers chats (exact) and its session logs (estimate).")
                        .small()
                        .color(p.faint),
                );
                self.details(ui, false);
                ui.add_space(10.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("FOXGIT CHATS").small().strong().color(p.faint));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        theme::segmented(ui, &["Today", "7 days", "30 days"], &mut self.range);
                    });
                });
                let since = now()
                    - match self.range {
                        0 => DAY,
                        1 => 7 * DAY,
                        _ => 30 * DAY,
                    };
                let s = summarize(&records, since);
                summary_ui(ui, &s);
            });
        if !open {
            self.open = false;
        }
    }

    /// Dev only (`FOXGIT_DEMO=usage[:window]`): made-up limits for screenshots.
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, window: bool) {
        let now = now();
        self.installed = Some((Instant::now(), true, true));
        let mut minutes = BTreeMap::new();
        minutes.insert(
            now - 2 * HOUR,
            Bucket {
                tokens: Tokens {
                    input: 42_000,
                    output: 180_000,
                    cache_read: 9_400_000,
                    cache_write: 610_000,
                },
                cost: 14.2,
                messages: 212,
            },
        );
        self.snap = vec![
            Status {
                fam: Some(Family::Claude),
                profile: None,
                dir: home().join(".claude"),
                windows: Vec::new(),
                block: active_block(&minutes, now),
                week: Bucket {
                    tokens: Tokens {
                        input: 410_000,
                        output: 2_100_000,
                        cache_read: 96_000_000,
                        cache_write: 5_200_000,
                    },
                    cost: 151.3,
                    messages: 2210,
                },
                read_at: now,
                found: true,
                ..Default::default()
            },
            Status {
                fam: Some(Family::Codex),
                profile: None,
                dir: home().join(".codex"),
                windows: vec![
                    Window {
                        label: "5h".into(),
                        used: 41.0,
                        resets_at: Some(now + 3 * HOUR),
                    },
                    Window {
                        label: "week".into(),
                        used: 93.0,
                        resets_at: Some(now + 4 * DAY),
                    },
                ],
                plan: Some("pro".into()),
                read_at: now,
                found: true,
                ..Default::default()
            },
        ];
        // as if a Claude Code chat had just reported them
        observe_claude(
            None,
            Window {
                label: "5h".into(),
                used: 62.0,
                resets_at: Some(now + 2 * HOUR + 1200),
            },
        );
        observe_claude(
            None,
            Window {
                label: "week".into(),
                used: 81.0,
                resets_at: Some(now + 3 * DAY),
            },
        );
        let rec = |ago: i64, repo: &str, agent: &str, model: &str, i: u64, o: u64, c: f64| {
            record(Record {
                at: now - ago,
                repo: format!("/tmp/{repo}"),
                agent: agent.into(),
                model: model.into(),
                tokens: Tokens {
                    input: i,
                    output: o,
                    cache_read: i * 20,
                    cache_write: i,
                },
                cost: c,
            });
        };
        if records().is_empty() {
            rec(
                600,
                "shop-api",
                "Claude Code",
                "claude-sonnet-5-5",
                12_000,
                3_400,
                0.42,
            );
            rec(3 * HOUR, "shop-api", "Codex", "gpt-5.5", 31_000, 5_100, 0.0);
            rec(
                DAY + 60,
                "web-app",
                "Claude Code",
                "claude-opus-5-5",
                52_000,
                9_800,
                1.85,
            );
            rec(
                3 * DAY,
                "web-app",
                "Gemini CLI",
                "gemini-3-pro",
                22_000,
                4_000,
                0.0,
            );
        }
        self.open = window;
    }
}

fn who(st: &Status) -> String {
    let fam = st.fam.map_or("Agent", Family::name);
    match &st.profile {
        Some(p) => format!("{fam} · {p}"),
        None => fam.to_string(),
    }
}

/// "14:20", or "Tue 09:00" when it's not today.
pub fn when(at: i64, now: i64) -> String {
    use chrono::TimeZone;
    let Some(t) = chrono::Local.timestamp_opt(at, 0).single() else {
        return String::new();
    };
    let today = chrono::Local
        .timestamp_opt(now, 0)
        .single()
        .map(|n| n.date_naive());
    if Some(t.date_naive()) == today {
        t.format("%H:%M").to_string()
    } else if at - now < 6 * DAY {
        t.format("%a %H:%M").to_string()
    } else {
        t.format("%b %-d").to_string()
    }
}

fn level_color(pct: f32, p: &theme::Palette) -> egui::Color32 {
    if pct > 90.0 {
        p.red
    } else if pct > 75.0 {
        p.yellow
    } else {
        p.subtext
    }
}

fn limit_bar(ui: &mut egui::Ui, w: &Window, now: i64, compact: bool) {
    let p = pal(ui);
    let current = w.current(now);
    let used = if current { w.used } else { 0.0 };
    ui.horizontal(|ui| {
        ui.add_sized(
            [78.0, 16.0],
            egui::Label::new(RichText::new(&w.label).small().color(p.subtext)),
        );
        let width = if compact { 140.0 } else { 220.0 };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 4.0, p.surface1);
        let mut fill = rect;
        fill.set_width(rect.width() * (used / 100.0).clamp(0.0, 1.0));
        let c = if used > 90.0 {
            p.red
        } else if used > 75.0 {
            p.yellow
        } else {
            p.green
        };
        ui.painter().rect_filled(fill, 4.0, c);
        let text = match (current, w.resets_at) {
            (true, Some(r)) => format!("{used:.0}% · resets {}", when(r, now)),
            (true, None) => format!("{used:.0}%"),
            (false, _) => "reset since — 0%".to_string(),
        };
        ui.label(RichText::new(text).small().color(level_color(used, p)));
    });
}

fn turns(n: usize) -> String {
    if n == 1 {
        "1 turn".into()
    } else {
        format!("{n} turns")
    }
}

fn summary_ui(ui: &mut egui::Ui, s: &Summary) {
    let p = pal(ui);
    if s.total.turns == 0 {
        ui.label(
            RichText::new(
                "No agent turns in this period yet. Usage is recorded for chats run in FoxLayers.",
            )
            .color(p.faint),
        );
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(turns(s.total.turns))
                .strong()
                .color(p.text_strong),
        );
        ui.label(RichText::new(s.total.tokens.describe()).color(p.subtext));
        if s.total.cost > 0.0 {
            ui.label(
                RichText::new(format!("≈ ${:.2} at API prices", s.total.cost)).color(p.subtext),
            );
        }
    });
    for (title, rows) in [
        ("Per repository", &s.by_repo),
        ("Per agent", &s.by_agent),
        ("Per model", &s.by_model),
    ] {
        ui.add_space(6.0);
        ui.label(RichText::new(title).small().strong().color(p.faint));
        egui::Grid::new(("usage_grid", title))
            .num_columns(4)
            .spacing([18.0, 3.0])
            .striped(true)
            .show(ui, |ui| {
                for (name, a) in rows.iter().take(12) {
                    ui.label(RichText::new(name).color(p.text));
                    ui.label(RichText::new(turns(a.turns)).small().color(p.faint));
                    ui.label(RichText::new(a.tokens.describe()).small().color(p.subtext));
                    ui.label(
                        RichText::new(if a.cost > 0.0 {
                            format!("${:.2}", a.cost)
                        } else {
                            "—".into()
                        })
                        .small()
                        .color(p.subtext),
                    );
                    ui.end_row();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shapes copied from real local logs (Claude Code 2.1.330, Codex 0.171/0.172); contents
    // replaced.
    const CLAUDE_A: &str = r#"{"parentUuid":"p","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_01A","type":"message","role":"assistant","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":33952,"cache_read_input_tokens":6706,"output_tokens":239,"service_tier":"standard"}},"requestId":"req_01A","type":"assistant","uuid":"u1","timestamp":"2026-12-08T07:46:28.817Z","sessionId":"s1","version":"2.1.330"}"#;
    const CODEX: &str = r#"{"timestamp":"2026-12-07T10:05:44.928Z","ordinal":10699,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":218100569,"cached_input_tokens":213956736,"output_tokens":683696},"last_token_usage":{"input_tokens":129702,"cached_input_tokens":129408,"output_tokens":219}},"rate_limits":{"limit_id":"codex","limit_name":null,"primary":{"used_percent":41.0,"window_minutes":300,"resets_at":1796889237},"secondary":{"used_percent":93.0,"window_minutes":10080,"resets_at":1797289237},"credits":{"has_credits":false},"plan_type":"prolite"}}}"#;

    #[test]
    fn claude_log_lines() {
        let (k, at, model, t) = claude_log_line(CLAUDE_A).unwrap();
        assert_eq!(model, "claude-opus-5-5");
        assert_eq!(at, parse_ts("2026-12-08T07:46:28Z").unwrap());
        assert_eq!(
            t,
            Tokens {
                input: 2,
                output: 239,
                cache_read: 6706,
                cache_write: 33952
            }
        );
        // the same message written again (another content block) has the same key
        let again = CLAUDE_A.replace("\"uuid\":\"u1\"", "\"uuid\":\"u2\"");
        assert_eq!(claude_log_line(&again).unwrap().0, k);
        let other = CLAUDE_A.replace("msg_01A", "msg_01B");
        assert_ne!(claude_log_line(&other).unwrap().0, k);
        // user lines, broken lines, synthetic messages
        assert!(claude_log_line(r#"{"type":"user","message":{"usage":{}}}"#).is_none());
        assert!(claude_log_line("{\"type\":\"assistant\",\"usage\"").is_none());
        assert!(claude_log_line(&CLAUDE_A.replace("claude-opus-5-5", "<synthetic>")).is_none());
        // cost: Opus 5.5 = $4 / $20, cache read $0.20, cache write 1.25 × input
        let c = claude_cost(&model, &t);
        let want = (2.0 * 4.0 + 239.0 * 20.0 + 6706.0 * 0.20 + 33952.0 * 5.0) / 1e6;
        assert!((c - want).abs() < 1e-9, "{c} vs {want}");
    }

    #[test]
    fn codex_limits_from_token_count() {
        let l = codex_log_line(CODEX).unwrap();
        assert_eq!(l.limit_id, "codex");
        assert_eq!(l.plan.as_deref(), Some("prolite"));
        assert_eq!(
            l.windows,
            vec![
                Window {
                    label: "5h".into(),
                    used: 41.0,
                    resets_at: Some(1796889237)
                },
                Window {
                    label: "week".into(),
                    used: 93.0,
                    resets_at: Some(1797289237)
                }
            ]
        );
        // weekly-only plans: primary is the week, secondary null
        let weekly = CODEX
            .replace(r#""window_minutes":300"#, r#""window_minutes":10080"#)
            .replace(
                r#""secondary":{"used_percent":93.0,"window_minutes":10080,"resets_at":1797289237}"#,
                r#""secondary":null"#,
            );
        let l = codex_log_line(&weekly).unwrap();
        assert_eq!(l.windows.len(), 1);
        assert_eq!(l.windows[0].label, "week");
        // older logs: resets_in_seconds relative to the event
        let old = r#"{"timestamp":"2025-09-01T10:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":12.5,"window_minutes":300,"resets_in_seconds":600}}}}"#;
        let l = codex_log_line(old).unwrap();
        assert_eq!(
            l.windows[0].resets_at,
            Some(parse_ts("2025-09-01T10:10:00Z").unwrap())
        );
        assert!(codex_log_line(
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#
        )
        .is_none());
    }

    #[test]
    fn codex_latest_reads_the_newest_file_from_its_end() {
        let d = tempfile::tempdir().unwrap();
        let day = d.path().join("sessions/2026/12/07");
        std::fs::create_dir_all(&day).unwrap();
        let mut big = String::new();
        // a long log whose last token_count is the one that counts
        for i in 0..3000 {
            big.push_str(&format!(
                "{{\"type\":\"response_item\",\"payload\":{{\"n\":{i},\"pad\":\"{}\"}}}}\n",
                "x".repeat(200)
            ));
        }
        big.push_str(&CODEX.replace("41.0", "10.0"));
        big.push('\n');
        big.push_str(CODEX);
        big.push('\n');
        big.push_str("{\"type\":\"event_msg\",\"payload\":{\"type\":\"agent_message\"}}\n");
        std::fs::write(day.join("rollout-a.jsonl"), big).unwrap();
        let got = codex_latest(d.path(), now());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].windows[0].used, 41.0);
    }

    #[test]
    fn five_hour_blocks_like_ccusage() {
        let t0 = parse_ts("2026-12-08T09:17:00Z").unwrap();
        let mut m = BTreeMap::new();
        let b = |n: u64| Bucket {
            tokens: Tokens {
                input: n,
                ..Default::default()
            },
            cost: 0.0,
            messages: 1,
        };
        m.insert(t0, b(10));
        m.insert(t0 + 2 * HOUR, b(20));
        // 09:00 + 5h = 14:00 → a new block at 14:00
        m.insert(t0 + 5 * HOUR, b(5));
        // a gap of more than five hours → another block
        m.insert(t0 + 12 * HOUR, b(1));
        let bl = blocks(&m);
        assert_eq!(bl.len(), 3);
        assert_eq!(bl[0].start, parse_ts("2026-12-08T09:00:00Z").unwrap());
        assert_eq!(bl[0].end, parse_ts("2026-12-08T14:00:00Z").unwrap());
        assert_eq!(bl[0].use_.tokens.input, 30);
        assert_eq!(bl[0].use_.messages, 2);
        assert_eq!(bl[1].start, parse_ts("2026-12-08T14:00:00Z").unwrap());
        assert_eq!(bl[2].start, parse_ts("2026-12-08T21:00:00Z").unwrap());
        // active: still inside the last block
        let a = active_block(&m, t0 + 12 * HOUR + 600).unwrap();
        assert_eq!(a.use_.tokens.input, 1);
        assert!(active_block(&m, t0 + 20 * HOUR).is_none());
        assert_eq!(sum_since(&m, t0 + HOUR).tokens.input, 26);
    }

    #[test]
    fn claude_scan_dedupes_and_reads_only_new_lines() {
        let d = tempfile::tempdir().unwrap();
        let proj = d.path().join("projects/-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let now = parse_ts("2026-12-08T08:00:00Z").unwrap();
        let f = proj.join("s1.jsonl");
        let again = CLAUDE_A.replace("\"uuid\":\"u1\"", "\"uuid\":\"u2\"");
        std::fs::write(&f, format!("{CLAUDE_A}\n{again}\n{{\"type\":\"user\"}}\n")).unwrap();
        let mut s = ClaudeScan::default();
        s.scan(d.path(), now);
        let b = active_block(&s.minutes, now).unwrap();
        assert_eq!(b.use_.messages, 1, "the repeated message counts once");
        assert_eq!(b.use_.tokens.output, 239);
        // a second message, appended (half a line first: not read until complete)
        let next = CLAUDE_A
            .replace("msg_01A", "msg_01C")
            .replace("07:46:28", "07:50:00");
        let (head, tail) = next.split_at(40);
        {
            use std::io::Write;
            let mut h = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
            write!(h, "{head}").unwrap();
        }
        s.scan(d.path(), now);
        assert_eq!(active_block(&s.minutes, now).unwrap().use_.messages, 1);
        {
            use std::io::Write;
            let mut h = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
            writeln!(h, "{tail}").unwrap();
        }
        s.scan(d.path(), now);
        let b = active_block(&s.minutes, now).unwrap();
        assert_eq!(b.use_.messages, 2);
        assert_eq!(b.use_.tokens.output, 478);
    }

    #[test]
    fn stream_events_give_turns_and_limits() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1796889237,"rateLimitType":"five_hour","utilization":0.62},"uuid":"x","session_id":"s"}"#,
        )
        .unwrap();
        assert_eq!(
            claude_rate_limit(&v),
            Some(Window {
                label: "5h".into(),
                used: 62.0,
                resets_at: Some(1796889237)
            })
        );
        let v: serde_json::Value = serde_json::from_str(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day_opus"}}"#,
        )
        .unwrap();
        assert_eq!(claude_rate_limit(&v).unwrap().used, 100.0);
        assert_eq!(claude_rate_limit(&v).unwrap().label, "Opus week");

        let r: serde_json::Value = serde_json::from_str(
            r#"{"type":"result","subtype":"success","total_cost_usd":0.25,"usage":{"input_tokens":10,"cache_creation_input_tokens":200,"cache_read_input_tokens":3000,"output_tokens":40},"modelUsage":{"claude-haiku-5-5":{"costUSD":0.01},"claude-sonnet-5-5":{"costUSD":0.24}}}"#,
        )
        .unwrap();
        let t = claude_turn(&r).unwrap();
        assert_eq!(t.model, "claude-sonnet-5-5");
        assert_eq!(t.cost, Some(0.25));
        assert_eq!(t.tokens.total(), 3250);
        let c: serde_json::Value = serde_json::from_str(
            r#"{"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122}}"#,
        )
        .unwrap();
        let t = codex_turn(&c).unwrap();
        assert_eq!(
            (t.tokens.input, t.tokens.cache_read, t.tokens.output),
            (315, 24448, 122)
        );
    }

    #[test]
    fn summaries_group_and_sort() {
        let r = |at: i64, repo: &str, agent: &str, model: &str, cost: f64| Record {
            at,
            repo: repo.into(),
            agent: agent.into(),
            model: model.into(),
            tokens: Tokens {
                input: 100,
                output: 10,
                ..Default::default()
            },
            cost,
        };
        let recs = vec![
            r(100, "/w/shop", "Claude Code", "sonnet", 0.5),
            r(200, "/w/shop", "Codex", "", 0.0),
            r(300, "/w/web", "Claude Code", "opus", 2.0),
            r(10, "/w/old", "Claude Code", "opus", 9.0),
        ];
        let s = summarize(&recs, 50);
        assert_eq!(s.total.turns, 3);
        assert!((s.total.cost - 2.5).abs() < 1e-9);
        assert_eq!(s.by_repo[0].0, "web");
        assert_eq!(s.by_repo[1].1.turns, 2);
        assert_eq!(s.by_agent[0].0, "Claude Code");
        assert_eq!(s.by_model.last().unwrap().0, "default");
        assert_eq!(short(1_234), "1.2k");
        assert_eq!(short(12_345_678), "12.3M");
    }

    /// `cargo test real_usage_logs -- --ignored --nocapture`: read this computer's Claude Code
    /// and Codex logs (read-only) and print what the chip would show, with timings.
    #[test]
    #[ignore]
    fn real_usage_logs() {
        let now = now();
        for s in sources(&[]) {
            let t = Instant::now();
            match s.fam {
                Family::Claude => {
                    let mut scan = ClaudeScan::default();
                    scan.scan(&s.dir, now);
                    let first = t.elapsed();
                    let t2 = Instant::now();
                    scan.scan(&s.dir, now);
                    let week = sum_since(&scan.minutes, now - 7 * DAY);
                    println!(
                        "Claude {:?}: first read {first:?}, again {:?}; block {:?}; week {} tokens, {} messages, ≈ ${:.0}",
                        s.dir,
                        t2.elapsed(),
                        active_block(&scan.minutes, now).map(|b| (short(b.use_.tokens.total()), b.use_.messages, when(b.end, now))),
                        short(week.tokens.total()),
                        week.messages,
                        week.cost
                    );
                }
                Family::Codex => {
                    let l = codex_latest(&s.dir, now);
                    println!(
                        "Codex {:?}: {:?}; {:?}",
                        s.dir,
                        t.elapsed(),
                        l.iter()
                            .map(|x| (x.limit_id.clone(), x.windows.clone()))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
    }
}
