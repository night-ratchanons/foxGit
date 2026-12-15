//! AI coding agents (Claude Code, Codex, Hermes) driven from FoxLayers.
//!
//! A task is a chat with one agent. Its first message creates a git worktree on an
//! `agent/<slug>` branch (the user's own working copy is never touched) and runs the agent's
//! CLI there headless; every later message runs it again, resuming the same agent session, so
//! the conversation carries on. Messages typed while the agent is busy wait in a queue. Output
//! (JSON lines) is parsed into chat lines: the agent's words, its tool calls, errors.
//! When done, the work is reviewed (worktree opened as a tab), merged, or discarded.

use crate::git;
pub mod archive;
pub mod attach;
pub mod automations;
mod background;
pub mod btw;
pub mod chatsearch;
mod checkpoint;
pub mod clis;
pub mod custom;
mod files;
pub mod hooks;
pub mod host;
mod markup;
mod meter;
pub mod overview;
pub mod panes;
pub mod remote;
pub mod signin;
mod steps;
mod suggest;
mod tasklinks;
pub mod workbench;
pub mod workspace;

pub use tasklinks::LinkedStart;

use crate::prompts::{Profile, Snippet};
use crate::shellenv;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{vec2, RichText};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_LOG: usize = 3000;
const SAVED_LOG: usize = 300;

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AgentKind {
    Claude,
    Codex,
    Hermes,
    // the newer CLIs: see agents/clis.rs
    Gemini,
    Cursor,
    OpenCode,
    Copilot,
    Amp,
    Aider,
    /// A custom agent from Settings (agents/custom.rs), by its id.
    Custom(u16),
}

/// How one turn runs: model, plan mode, whether it may run commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunOpts {
    pub run_commands: bool,
    /// Empty = the agent's default.
    pub model: String,
    /// Think and propose first, don't change files.
    pub plan: bool,
    /// Effort ("" = the agent's default; `clis::efforts`).
    pub effort: String,
}

const PLAN_PREFIX: &str =
    "Plan only for now: explain step by step what you would change and why. Don't edit files or run commands that change anything until I say go.\n\n";

impl AgentKind {
    /// The built-in agents (custom ones: `all()`).
    pub const ALL: [AgentKind; 9] = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Hermes,
        AgentKind::Gemini,
        AgentKind::Cursor,
        AgentKind::OpenCode,
        AgentKind::Copilot,
        AgentKind::Amp,
        AgentKind::Aider,
    ];

    /// Every agent that can be picked: the built-in ones, then the custom ones.
    pub fn all() -> Vec<AgentKind> {
        let mut v = Self::ALL.to_vec();
        v.extend(custom::ids().into_iter().map(AgentKind::Custom));
        v
    }

    pub fn name(self) -> &'static str {
        clis::name(self)
    }

    fn program(self) -> &'static str {
        clis::program(self)
    }

    pub fn install_url(self) -> &'static str {
        clis::install_url(self)
    }

    /// Full path of the CLI if it is installed (looked up on the login-shell PATH).
    pub fn find(self) -> Option<PathBuf> {
        match self {
            AgentKind::Custom(id) => custom::find(id),
            k => crate::desktop::which(k.program()),
        }
    }

    /// The headless command for one turn, and what to write to its stdin.
    #[cfg(test)]
    fn command(
        self,
        exe: &Path,
        prompt: &str,
        cwd: &Path,
        resume: Option<&str>,
        o: &RunOpts,
    ) -> (Command, Option<String>) {
        self.command_fork(exe, prompt, cwd, resume, o, false)
    }

    fn command_fork(
        self,
        exe: &Path,
        prompt: &str,
        cwd: &Path,
        resume: Option<&str>,
        o: &RunOpts,
        fork: bool,
    ) -> (Command, Option<String>) {
        let run_commands = o.run_commands;
        let mut c = Command::new(exe);
        // Claude Code has a real plan mode; the others get told
        let plan_text;
        let prompt = if o.plan && self != AgentKind::Claude {
            plan_text = format!("{PLAN_PREFIX}{prompt}");
            plan_text.as_str()
        } else {
            prompt
        };
        match self {
            AgentKind::Claude => {
                // stdin stays open for the turn: FoxLayers answers its permission prompts and
                // questions, and messages typed meanwhile reach it at its next step (host.rs)
                c.args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--input-format",
                    "stream-json",
                    "--permission-prompt-tool",
                    "stdio",
                    "--replay-user-messages",
                ]);
                c.args([
                    "--permission-mode",
                    if o.plan {
                        "plan"
                    } else if run_commands {
                        "auto"
                    } else {
                        "acceptEdits"
                    },
                ]);
                if !o.model.is_empty() {
                    c.args(["--model", &o.model]);
                }
                if !o.effort.is_empty() {
                    c.args(["--effort", &o.effort]);
                }
                if let Some(s) = resume {
                    c.args(["--resume", s]);
                    if fork {
                        c.arg("--fork-session");
                    }
                }
                // the prompt goes in on stdin as a stream-json message: no length limit
                (c, Some(host::user_line(prompt)))
            }
            AgentKind::Codex => {
                // Codex sandboxes its commands to the working directory. (`--full-auto` is
                // gone from codex-cli 0.17x; `--sandbox workspace-write` is what it meant.)
                c.args([
                    "exec",
                    "--json",
                    "--sandbox",
                    "workspace-write",
                    "--skip-git-repo-check",
                ]);
                if !o.model.is_empty() {
                    c.args(["-m", &o.model]);
                }
                if !o.effort.is_empty() {
                    c.arg("-c")
                        .arg(format!("model_reasoning_effort=\"{}\"", o.effort));
                }
                c.arg("-C").arg(cwd);
                for img in attach::images_in(prompt, cwd) {
                    c.arg("-i").arg(img);
                }
                if let Some(s) = resume {
                    c.args(["resume", s]);
                }
                c.arg(prompt);
                (c, None)
            }
            AgentKind::Hermes => {
                c.args([
                    "chat",
                    "--query-file",
                    "-",
                    "--oneshot",
                    "--format",
                    "stream-json",
                ])
                .arg("--in")
                .arg(cwd);
                if !o.model.is_empty() {
                    c.args(["-m", &o.model]);
                }
                if let Some(s) = resume {
                    c.args(["--resume", s]);
                }
                if run_commands && !o.plan {
                    c.arg("--yolo");
                }
                (c, Some(prompt.to_string()))
            }
            other => clis::command(other, exe, prompt, cwd, resume, o),
        }
    }

    /// Command line for the agent's own full-screen interface, resuming a session and/or
    /// starting with a first message.
    fn interactive_line(
        self,
        exe: &Path,
        resume: Option<&str>,
        prompt: Option<&str>,
        o: &RunOpts,
    ) -> String {
        let q = shell_quote(&exe.to_string_lossy());
        let raw = prompt.map(str::trim).filter(|p| !p.is_empty()).map(|p| {
            if o.plan && self != AgentKind::Claude {
                format!("{PLAN_PREFIX}{p}")
            } else {
                p.to_string()
            }
        });
        if let AgentKind::Custom(id) = self {
            return custom::get(id)
                .map(|c| c.terminal_line(exe, resume, raw.as_deref(), o))
                .unwrap_or(q);
        }
        let first = raw.as_deref().map(shell_quote);
        if !matches!(
            self,
            AgentKind::Claude | AgentKind::Codex | AgentKind::Hermes
        ) {
            return clis::interactive(self, &q, resume, first.as_deref(), o);
        }
        let mut c = match self {
            AgentKind::Hermes => format!("{q} chat"),
            _ => q,
        };
        if !o.model.is_empty() {
            let flag = if self == AgentKind::Claude {
                "--model"
            } else {
                "-m"
            };
            c.push_str(&format!(" {flag} {}", shell_quote(&o.model)));
        }
        if o.plan && self == AgentKind::Claude {
            c.push_str(" --permission-mode plan");
        }
        match (resume, self) {
            (Some(s), AgentKind::Codex) => c.push_str(&format!(" resume {}", shell_quote(s))),
            (Some(s), _) => c.push_str(&format!(" --resume {}", shell_quote(s))),
            (None, _) => {}
        }
        if let Some(f) = first {
            // Hermes: on a TTY, -q seeds the interactive session with this first turn
            if self == AgentKind::Hermes {
                c.push_str(&format!(" -q {f}"));
            } else {
                c.push_str(&format!(" {f}"));
            }
        }
        c
    }

    /// Whether a later message can continue the agent's own session.
    fn can_resume(self) -> bool {
        clis::can_resume(self)
    }
}

/// Each agent CLI and where it is (`None` = not installed).
type Installed = Vec<(AgentKind, Option<PathBuf>)>;

/// Quote for POSIX shells (and good enough for PowerShell when there are no quotes inside).
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c))
    {
        s.to_string()
    } else if cfg!(windows) {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Quitting FoxLayers stops agent runs: nobody would read their output any more, and the next
/// message resumes the same session.
impl Drop for Agents {
    fn drop(&mut self) {
        for t in &mut self.tasks {
            if let Some(r) = &t.runner {
                if let Ok(mut c) = r.child.lock() {
                    if let Some(child) = c.as_mut() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing the agents' JSON lines
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    Session(String),
    /// Something the agent says.
    Say(String),
    /// A streamed piece of what the agent says.
    SayDelta(String),
    /// A tool call, command or file edit.
    Act(String),
    /// Anything else worth a faint line.
    Note(String),
    Result {
        ok: bool,
        text: Option<String>,
        cost: Option<f64>,
    },
    Fail(String),
    /// The agent can't work: it isn't signed in (its message). Shown as a card with Sign in
    /// (`signin.rs`).
    SignIn(String),
    /// Tokens / cost of the turn (from the agent's result or usage event).
    Usage(crate::usage::Turn),
    /// A plan-limit window the agent reported (Claude Code `rate_limit_event`).
    Limit(crate::usage::Window),
    /// How much of the context window the conversation fills now (tokens — the latest model
    /// call's input, Claude Code).
    Context(u64),
    /// The model's context window (tokens).
    Window(u64),
    /// The conversation was compacted: tokens before → after (`auto` = by the agent itself).
    Compacted {
        before: u64,
        after: u64,
        auto: bool,
    },
    /// The agent asks before doing something, or asks a question (`host.rs`).
    Ask(host::Ask),
    /// A message we wrote on its stdin was taken in (Claude Code `--replay-user-messages`).
    Taken,
    /// Its background tasks (Claude Code: `background.rs`).
    Bg(background::BgEv),
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
}

/// `p` relative to the worktree. `cwd` may hold two spellings separated by a NUL: the path
/// FoxLayers uses and its canonical form (agents report physical paths, e.g. /private/var on macOS).
fn short_path(p: &str, cwd: &str) -> String {
    cwd.split('\0')
        .filter(|c| !c.is_empty())
        .find_map(|c| p.strip_prefix(c))
        .map(|r| r.trim_start_matches('/').to_string())
        .unwrap_or_else(|| p.to_string())
}

/// The model last picked in New chat for `kind` ("" = the agent's default).
fn last_model(last: &[(AgentKind, String)], kind: AgentKind) -> String {
    last.iter()
        .rev()
        .find(|(k, _)| *k == kind)
        .map(|(_, m)| m.clone())
        .unwrap_or_default()
}

/// Title of a chat started without a first message (renamed after the first one).
const NEW_CHAT: &str = "New chat";

pub(crate) fn first_line(t: &str, max: usize) -> String {
    let l = t.lines().next().unwrap_or("").trim();
    if l.chars().count() > max {
        format!("{}…", l.chars().take(max).collect::<String>())
    } else {
        l.to_string()
    }
}

/// Describe a Claude Code tool call in a few words.
fn describe_tool(name: &str, input: &Value, cwd: &str) -> String {
    let path = |k: &str| s(input, k).map(|p| short_path(&p, cwd)).unwrap_or_default();
    match name {
        "Bash" => format!(
            "$ {}",
            first_line(&s(input, "command").unwrap_or_default(), 120)
        ),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => format!("{name} {}", path("file_path")),
        "Read" => format!("Read {}", path("file_path")),
        "Glob" | "Grep" => format!("{name} {}", s(input, "pattern").unwrap_or_default()),
        "WebFetch" => format!("Fetch {}", s(input, "url").unwrap_or_default()),
        "WebSearch" => format!(
            "Search \u{201C}{}\u{201D}",
            s(input, "query").unwrap_or_default()
        ),
        "TodoWrite" => "Update the plan".into(),
        "Task" | "Agent" => format!("Sub-agent: {}", s(input, "description").unwrap_or_default()),
        other => other.to_string(),
    }
}

pub fn parse_line(kind: AgentKind, line: &str, cwd: &Path) -> Vec<Ev> {
    // agents without JSON output (Aider, plain-text custom agents): the words as they come
    if clis::is_text(kind) {
        return vec![Ev::SayDelta(format!("{}\n", line.trim_end()))];
    }
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![Ev::Note(line.to_string())];
    };
    let canon = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let cwd = format!("{}\0{}", cwd.display(), canon.display());
    match kind {
        AgentKind::Claude => parse_claude(&v, &cwd),
        AgentKind::Codex => parse_codex(&v, &cwd),
        AgentKind::Hermes => parse_generic(&v),
        other => clis::parse(other, &v, &cwd),
    }
}

fn parse_claude(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    match v["type"].as_str().unwrap_or("") {
        "system" if v["subtype"] == "init" => {
            if let Some(id) = s(v, "session_id") {
                out.push(Ev::Session(id));
            }
        }
        "system" if v["subtype"] == "compact_boundary" => {
            let m = &v["compact_metadata"];
            out.push(Ev::Compacted {
                before: m["pre_tokens"].as_u64().unwrap_or(0),
                after: m["post_tokens"].as_u64().unwrap_or(0),
                auto: m["trigger"].as_str() != Some("manual"),
            });
        }
        // background tasks: the set running now, one ended
        "system" => out.extend(background::parse_claude(v).map(Ev::Bg)),
        "control_request" => out.extend(host::parse_ask(v).map(Ev::Ask)),
        "assistant" => {
            // Claude Code's own message when it can't reach the model: "Not logged in · Please
            // run /login" with `"error": "authentication_failed"` — not an answer
            let signin = v["error"].as_str() == Some("authentication_failed");
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                match b["type"].as_str() {
                    Some("text") => {
                        if let Some(t) = s(b, "text") {
                            out.push(if signin { Ev::SignIn(t) } else { Ev::Say(t) });
                        }
                    }
                    Some("tool_use") => out.push(Ev::Act(describe_tool(
                        b["name"].as_str().unwrap_or("tool"),
                        &b["input"],
                        cwd,
                    ))),
                    _ => {}
                }
            }
            // the context it read for this call (not a sub-agent's)
            let u = &v["message"]["usage"];
            if v["parent_tool_use_id"].is_null() && u.is_object() {
                let n = [
                    "input_tokens",
                    "cache_read_input_tokens",
                    "cache_creation_input_tokens",
                ]
                .iter()
                .filter_map(|k| u[*k].as_u64())
                .sum::<u64>();
                if n > 0 {
                    out.push(Ev::Context(n));
                }
            }
        }
        "user" if host::is_replay_of_ours(v) => out.push(Ev::Taken),
        "user" => {
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                if b["type"] == "tool_result" && b["is_error"] == true {
                    let text = match &b["content"] {
                        Value::String(t) => t.clone(),
                        other => other.to_string(),
                    };
                    out.push(Ev::Note(format!("Tool error: {}", first_line(&text, 160))));
                }
            }
        }
        "rate_limit_event" => out.extend(crate::usage::claude_rate_limit(v).map(Ev::Limit)),
        "result" => {
            if let Some(id) = s(v, "session_id") {
                out.push(Ev::Session(id));
            }
            // with usage, the cost travels with it (counted once, in `Task::add_usage`)
            let turn = crate::usage::claude_turn(v);
            let cost = if turn.is_some() {
                None
            } else {
                v["total_cost_usd"].as_f64()
            };
            out.extend(turn.map(Ev::Usage));
            let window = v["modelUsage"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
                .filter_map(|m| m["contextWindow"].as_u64())
                .max();
            out.extend(window.map(Ev::Window));
            let ok =
                v["is_error"] != true && v["subtype"].as_str().unwrap_or("success") == "success";
            out.push(Ev::Result {
                ok,
                text: s(v, "result"),
                cost,
            });
        }
        _ => {}
    }
    out
}

fn parse_codex(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    let t = v["type"].as_str().unwrap_or("");
    match t {
        "thread.started" => {
            if let Some(id) = s(v, "thread_id") {
                out.push(Ev::Session(id));
            }
        }
        "item.started" | "item.completed" => {
            let item = &v["item"];
            let it = item["type"]
                .as_str()
                .or(item["item_type"].as_str())
                .unwrap_or("");
            match (it, t) {
                ("agent_message", "item.completed") => {
                    if let Some(x) = s(item, "text") {
                        out.push(Ev::Say(x));
                    }
                }
                ("command_execution", "item.started") => out.push(Ev::Act(format!(
                    "$ {}",
                    first_line(&s(item, "command").unwrap_or_default(), 120)
                ))),
                ("file_change", "item.completed") => {
                    for c in item["changes"].as_array().into_iter().flatten() {
                        if let Some(p) = s(c, "path") {
                            out.push(Ev::Act(format!("Edit {}", short_path(&p, cwd))));
                        }
                    }
                }
                ("error", _) => {
                    let m = s(item, "message").unwrap_or_default();
                    // "Falling back from WebSockets to HTTPS transport." — it carries on
                    if m.starts_with("Falling back from") && !signin::failed_text(&m) {
                        out.push(Ev::Note(first_line(&m, 160)));
                    } else {
                        out.push(Ev::Fail(m));
                    }
                }
                _ => {}
            }
        }
        "turn.completed" => out.extend(crate::usage::codex_turn(v).map(Ev::Usage)),
        "turn.failed" => out.push(Ev::Fail(
            s(&v["error"], "message").unwrap_or_else(|| "The turn failed".into()),
        )),
        "error" => {
            let m = s(v, "message").unwrap_or_else(|| v.to_string());
            // "Reconnecting... 2/5 (…)": it tries again by itself — unless it's a sign-in
            // problem, which no retry fixes (`Task::apply` turns that into a card)
            if m.starts_with("Reconnecting...") && !signin::failed_text(&m) {
                out.push(Ev::Note(m));
            } else {
                out.push(Ev::Fail(m));
            }
        }
        _ => {}
    }
    out
}

/// Tolerant parsing for agents whose event shapes vary (Hermes): pick out a session id, text,
/// tool calls, results and errors by their usual field names.
fn parse_generic(v: &Value) -> Vec<Ev> {
    let mut out = Vec::new();
    for k in ["session_id", "sessionId", "thread_id", "session"] {
        if let Some(id) = s(v, k) {
            out.push(Ev::Session(id));
            break;
        }
    }
    let t = v["type"]
        .as_str()
        .or(v["event"].as_str())
        .unwrap_or("")
        .to_lowercase();
    let text = || {
        [
            "text", "content", "message", "response", "result", "output", "delta",
        ]
        .iter()
        .find_map(|k| s(v, k))
    };
    if t.contains("error") || t.contains("fail") {
        out.push(Ev::Fail(
            s(v, "error")
                .or_else(|| s(&v["error"], "message"))
                .or_else(text)
                .unwrap_or_else(|| v.to_string()),
        ));
    } else if t.contains("delta") || t.contains("token") || t.contains("chunk") {
        if let Some(x) = ["delta", "text", "content", "token"].iter().find_map(|k| {
            v.get(*k)
                .and_then(Value::as_str)
                .filter(|x| !x.is_empty())
                .map(String::from)
        }) {
            out.push(Ev::SayDelta(x));
        }
    } else if t.contains("tool") || t.contains("command") {
        let name = s(v, "name")
            .or_else(|| s(v, "tool"))
            .or_else(|| s(v, "tool_name"))
            .unwrap_or_else(|| "tool".into());
        let arg = ["command", "path", "file", "query", "url"]
            .iter()
            .find_map(|k| {
                s(v, k)
                    .or_else(|| s(&v["args"], k))
                    .or_else(|| s(&v["input"], k))
            });
        if !t.contains("result") && !t.contains("output") {
            out.push(Ev::Act(match arg {
                Some(a) => format!("{name}: {}", first_line(&a, 120)),
                None => name,
            }));
        }
    } else if t.contains("result")
        || t.contains("final")
        || t.contains("done")
        || t.contains("complete")
    {
        out.push(Ev::Result {
            ok: v["is_error"] != true
                && v["success"] != false
                && v["exit_code"].as_i64().unwrap_or(0) == 0,
            text: text(),
            cost: v["total_cost_usd"].as_f64().or(v["cost"].as_f64()),
        });
    } else if let Some(x) = text() {
        out.push(Ev::Say(x));
    }
    out
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    Running,
    /// Waiting for your next message.
    Idle,
    Failed,
    Stopped,
    Merged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    You,
    Agent,
    Tool,
    Info,
    Error,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Line {
    pub role: Role,
    pub text: String,
    /// Turn summary / how a message was sent (`workbench::model::Meta`); none on older lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<workbench::model::Meta>,
}

/// What a background run sends back.
enum Msg {
    Ev(Ev),
    Stderr(String),
    Failed(String),
    Exited(Option<i32>),
    /// Taken just before the agent started on this message.
    Checkpoint(checkpoint::Checkpoint),
    /// Messages typed while it worked that the run ended without reading: they go next.
    Unread(Vec<String>),
}

struct Runner {
    rx: Receiver<Msg>,
    child: Arc<Mutex<Option<Child>>>,
    /// Whether this run produced a result event (otherwise the exit code decides).
    got_result: bool,
    /// Claude Code: its open stdin for the turn (answers, messages typed meanwhile, Stop).
    io: Option<Arc<Mutex<host::Io>>>,
    /// Since its last turn's result, with nothing new taken in: only its background tasks keep
    /// the run (and its stdin) going — closed after `BG_IDLE` so a dev server it left running
    /// doesn't keep the chat "working" for ever.
    idle_since: Option<Instant>,
}

/// How long a run that only waits on its background tasks keeps its stdin open for new
/// messages (Claude Code then stops them itself — like before, 10 minutes after its last turn).
const BG_IDLE: Duration = Duration::from_secs(10 * 60);

impl Runner {
    /// Write a line on the turn's open stdin (false = it's closed, or not that kind of run).
    fn with_io<R>(&self, f: impl FnOnce(&mut host::Io) -> R) -> Option<R> {
        let io = self.io.as_ref()?;
        let mut g = io.lock().ok()?;
        g.open().then(|| f(&mut g))
    }
}

pub struct Task {
    pub id: u64,
    pub kind: AgentKind,
    pub title: String,
    /// Main repository (where merges happen).
    pub repo: PathBuf,
    pub worktree: PathBuf,
    pub branch: String,
    pub base: String,
    pub run_commands: bool,
    pub status: Status,
    pub session: Option<String>,
    pub log: Vec<Line>,
    pub cost: f64,
    /// Files with changes in the worktree, commits on the branch.
    pub changes: (usize, usize),
    worktree_ready: bool,
    queue: VecDeque<String>,
    input: String,
    started: Option<Instant>,
    runner: Option<Runner>,
    /// Chat, Changes or Terminal.
    pub pane: Pane,
    /// Terminals in the agent's copy: its own interface, shells, scripts.
    run: crate::runner::RunPanel,
    /// Model for this chat ("" = the agent's default).
    pub model: String,
    /// Plan mode: propose before changing anything.
    pub plan: bool,
    /// Profile (separate account / config folder of the CLI).
    pub profile: Option<String>,
    envs: Vec<(String, String)>,
    /// Chats started together on the same task, to compare (id of the first one).
    pub group: Option<u64>,
    review: crate::agent_review::Review,
    renaming: Option<String>,
    /// Started in Chat or Terminal mode.
    mode: StartMode,
    /// Command to type into the terminal once it's open (the agent's interface).
    launch: Option<String>,
    /// The worktree being created for a Terminal-mode chat.
    creating: Option<Receiver<Result<(), String>>>,
    /// Checkpoints, auto-test, reviewer, fork, auto PR …
    x: Extra,
}

/// The newer per-chat features, kept together.
#[derive(Default)]
struct Extra {
    /// Before every message: restore the agent's copy to any of them.
    checkpoints: Vec<checkpoint::Checkpoint>,
    /// The state just before the last restore (to undo it).
    undo: Option<checkpoint::Checkpoint>,
    /// Said in front of the next message (e.g. "I reverted your changes to …").
    pending_note: Option<String>,
    /// Run the tests after every turn and send failures back.
    auto_test: bool,
    auto_tries: u32,
    testing: Option<Receiver<Result<String, String>>>,
    test_cmd: String,
    /// Open a draft pull request once it's done.
    auto_pr: bool,
    pr_opened: bool,
    /// Its base (None = the chat's base) — the ClickUp start bar's "into [branch]".
    pr_base: Option<String>,
    /// Open it ready for review instead of as a draft.
    pr_ready: bool,
    /// "Work right on [branch]" (the ClickUp start bar): when it's done, the agent's commits
    /// go onto this branch (a fast-forward when it can).
    land: Option<String>,
    /// "Merge into [branch]" when it's done (`merge_push`: and push what changed).
    merge_into: Option<String>,
    merge_push: bool,
    /// The finish (land / merge) was started — once.
    finish_started: bool,
    /// Works right in the project's folder (`NewTask::here`); `here_start` = the commit it
    /// started on (what its Changes are compared with).
    here: bool,
    here_start: Option<String>,
    /// A second agent reviewing this one's changes.
    reviewer: Option<Runner>,
    review_kind: Option<AgentKind>,
    review_text: String,
    review_busy_since: Option<Instant>,
    /// Claude session to fork on the first message (Fork chat).
    fork_from: Option<String>,
    /// The workspace's run command (Terminal tab ▶ Run app).
    run_cmd: String,
    /// Copy files / install before the first run.
    setup: Option<workspace::Setup>,
    /// The agent program this chat was started with (found again on the PATH after a restart).
    exe: Option<PathBuf>,
    /// Its work goes onto this existing branch (see `PushTarget`).
    push_to: Option<PushTarget>,
    /// The Files tab (tree + preview of the agent's copy).
    files: files::Files,
    /// Tokens used by this chat so far (see `meter.rs`).
    tokens: crate::usage::Tokens,
    /// What the agent's own hooks last said (working / needs you / done — `hooks.rs`).
    hook: hooks::State,
    /// Split panes (`panes.rs`).
    panes: panes::Layout,
    /// Messages lined up, each sent when the agent finishes the one before (`steps.rs`).
    steps: steps::Steps,
    /// ClickUp tasks this chat works on (`tasklinks.rs`).
    links: Vec<crate::clickup::Link>,
    /// The chat page's own state (`workbench.rs`).
    wb: workbench::ChatState,
    /// This turn failed because the agent isn't signed in: its card is in the chat (once).
    signin_card: bool,
    /// The message to send again once it's signed in (`signin.rs`).
    signin_retry: Option<String>,
    /// `/login` was typed: `Agents::poll` opens the Sign in window.
    signin_request: bool,
    /// The agent's session before this turn — a turn that never reached the model keeps it.
    session_before: Option<String>,
    /// What the agent asks now and waits for: a permission, a question (`host.rs`).
    asks: Vec<host::Ask>,
    /// "Always allow" rules of this chat (`host::rule_matches`).
    allow: Vec<String>,
    /// How full its context window is: (tokens in use, the window; 0 = unknown).
    context: (u64, u64),
    /// Effort of the next turns ("" = the agent's default; `clis::efforts`).
    effort: String,
    /// The turn hit a usage limit: when to carry on by itself (Unix seconds), and what to send.
    resume_at: Option<(i64, String)>,
    /// A plan-limit window seen at 100 % this turn: when it resets.
    limit_hit: Option<i64>,
    /// Stop asked it to end its turn (an interrupt) at this time: killed if it hasn't in 5 s.
    stop_at: Option<Instant>,
    /// Side questions (`/btw`, `btw.rs`).
    btw: btw::Btw,
    /// The suggested next message (`suggest.rs`).
    suggest: suggest::Suggest,
    /// What it runs in the background this run (`background.rs`; never saved).
    bg: background::Background,
    /// When its last turn ended (Unix seconds; saved) — "done 3m 12s ago" on the Dashboard.
    ended_at: Option<i64>,
    /// When it last asked something mid-turn (a permission, a question; not saved).
    asked_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Pane {
    #[default]
    Chat,
    Changes,
    Files,
    Terminal,
    /// The inspector's Preview tab.
    Preview,
    /// The inspector's PR & CI tab.
    Pr,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedTask {
    id: u64,
    kind: AgentKind,
    title: String,
    repo: PathBuf,
    worktree: PathBuf,
    branch: String,
    base: String,
    run_commands: bool,
    status: Status,
    session: Option<String>,
    #[serde(default)]
    log: Vec<Line>,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    mode: StartMode,
    #[serde(default)]
    model: String,
    #[serde(default)]
    plan: bool,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    group: Option<u64>,
    #[serde(default)]
    checkpoints: Vec<checkpoint::Checkpoint>,
    #[serde(default)]
    auto_test: bool,
    #[serde(default)]
    auto_pr: bool,
    #[serde(default)]
    pr_opened: bool,
    /// Auto PR's base (None = the chat's base) and whether it's ready for review (not a draft).
    #[serde(default)]
    pr_base: Option<String>,
    #[serde(default)]
    pr_ready: bool,
    /// The finish chosen in ClickUp's start bar (`Extra::land` / `merge_into` / `merge_push`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    land: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merge_into: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    merge_push: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    finish_started: bool,
    /// Works right in the project's folder, from this commit (`Extra::here` / `here_start`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    here: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    here_start: Option<String>,
    #[serde(default)]
    fork_from: Option<String>,
    #[serde(default)]
    push_to: Option<PushTarget>,
    #[serde(default)]
    tokens: crate::usage::Tokens,
    #[serde(default)]
    panes: panes::Layout,
    /// Steps still waiting (`steps.rs`).
    #[serde(default)]
    steps: Vec<String>,
    /// ClickUp tasks it works on (`tasklinks.rs`); for one by one, each step's task is found by
    /// the tag line in its text.
    #[serde(default)]
    clickup: Vec<crate::clickup::Link>,
    /// "Always allow" rules (`Extra::allow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    allow: Vec<String>,
    /// Context in use / the window (`Extra::context`).
    #[serde(default)]
    context: (u64, u64),
    #[serde(default, skip_serializing_if = "String::is_empty")]
    effort: String,
    /// Carry on by itself after a usage limit (`Extra::resume_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resume_at: Option<(i64, String)>,
    /// When its last turn ended (`Extra::ended_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at: Option<i64>,
}

/// One row of the sidebar's AGENTS section.
pub struct RowInfo {
    pub id: u64,
    pub title: String,
    pub status: Status,
    pub kind: AgentKind,
    pub queued: usize,
    /// Started in Terminal mode.
    pub terminal: bool,
    /// Its hooks say it waits for you (a permission, a question).
    pub needs: bool,
}

/// Something the app has to do for a task (needs the job queue, tabs or a confirmation).
pub enum TaskAction {
    /// Merged chats to take off the list: (chat, repo, its copy, its branch). Their work is in
    /// the base already, so no question is asked; the copy and branch go, the chat is kept in
    /// the history (⌘K finds it).
    RemoveDone(Vec<(u64, PathBuf, PathBuf, String)>),
    /// `#` in the message box picked a ClickUp task: read it in full, link it to the chat and
    /// send it as the chat's next step.
    AddClickUpTask {
        task: u64,
        repo: PathBuf,
        clickup: String,
    },
    Review(PathBuf),
    Merge {
        task: u64,
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        message: String,
        commit_first: bool,
        squash: bool,
    },
    Discard {
        task: u64,
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
    },
    /// Push the agent's branch (committing its work first) and open GitHub's "new pull request".
    PushPr {
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        remote: String,
        message: String,
        commit_first: bool,
        compare_url: Option<String>,
        /// Branch the chat started from (the pull request's base).
        base: String,
        title: String,
    },
    Notify(String, bool),
    /// Commit the agent's work and push it onto an existing branch of the remote (`PushTarget`).
    PushTo {
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        target: PushTarget,
        message: String,
        commit_first: bool,
    },
    /// Commit + push the agent's branch, then open a pull request (Auto PR; a draft unless
    /// the ClickUp start bar said otherwise).
    AutoPr {
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        base: String,
        title: String,
        body: String,
        message: String,
        commit_first: bool,
        draft: bool,
        /// "Work right on [branch]": the commits go onto it first; the pull request is opened
        /// from it.
        land: Option<String>,
    },
    /// The finish chosen in ClickUp's start bar: put the work on `land` and / or merge it
    /// into `merge`, then push when `push` (`git::Op::AgentFinish`).
    Finish {
        task: u64,
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        message: String,
        land: Option<String>,
        merge: Option<String>,
        push: bool,
    },
    /// Put the agent's copy back to a checkpoint (`note` is told to the agent next time).
    Restore {
        task: u64,
        repo: PathBuf,
        worktree: PathBuf,
        head: String,
        snapshot: String,
        note: String,
    },
    /// Edit a file of the repository (agent instructions: CLAUDE.md / AGENTS.md).
    EditFile(PathBuf, String),
    /// Merge the base branch's new commits into the agent's copy.
    Sync {
        repo: PathBuf,
        worktree: PathBuf,
        base: String,
    },
    /// Show the board of this repository's chats (to compare runs).
    Board,
}

/// A task written down for later: everything New chat would start it with.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub id: u64,
    pub repo: PathBuf,
    pub repo_name: String,
    pub base: String,
    pub prompt: String,
    pub kind: AgentKind,
    #[serde(default)]
    pub also: Vec<AgentKind>,
    #[serde(default = "one")]
    pub copies: usize,
    pub mode: StartMode,
    pub model: String,
    pub plan: bool,
    pub profile: Option<String>,
    #[serde(default)]
    pub auto_pr: bool,
}

fn one() -> usize {
    1
}

/// What the board asks the app to do.
#[allow(clippy::large_enum_variant)] // one a frame at most
pub enum BoardAction {
    /// Open the New chat dialog (mode already set in `last_mode`).
    New,
    Open(u64),
    Act(TaskAction),
}

/// How a new chat starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum StartMode {
    /// FoxLayers's chat view (the agent runs headless per message).
    #[default]
    Chat,
    /// The agent's own full-screen interface in the built-in terminal.
    Terminal,
}

struct NewTask {
    repo: PathBuf,
    repo_name: String,
    base: String,
    prompt: String,
    /// The first picked agent.
    kind: AgentKind,
    /// More agents to run the same task on, side by side (to compare).
    also: Vec<AgentKind>,
    /// Runs per agent.
    copies: usize,
    mode: StartMode,
    run_commands: bool,
    model: String,
    plan: bool,
    profile: Option<String>,
    /// Open a draft pull request when it's done.
    auto_pr: bool,
    installed: Vec<(AgentKind, Option<PathBuf>)>,
    focus: bool,
    /// Push the work onto this existing branch (a pull request's) instead of opening a new PR.
    target: Option<PushTarget>,
    /// Right here: the agent works in the project's own folder on its current branch — no copy,
    /// no new branch (Merge / Update from base / Restore don't apply; Discard only forgets it).
    here: bool,
}

/// Where an agent chat's work goes instead of a new pull request: an existing branch on the
/// remote — a pull request's head (Address review) or the branch whose CI failed (Fix with
/// agent). The chat starts from `remote/branch`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PushTarget {
    pub remote: String,
    pub branch: String,
    #[serde(default)]
    pub pr: Option<u64>,
}

impl PushTarget {
    fn label(&self) -> String {
        match self.pr {
            Some(n) => format!("Push to #{n}"),
            None => format!("Push to {}", self.branch),
        }
    }
}

pub struct Agents {
    tasks: Vec<Task>,
    next_id: u64,
    pub last_kind: AgentKind,
    /// Chat or Terminal, as picked last time in New chat.
    pub last_mode: StartMode,
    /// The model picked last time in New chat, per agent (`Saved::agent_models`).
    pub last_models: Vec<(AgentKind, String)>,
    /// Agent profiles (separate accounts / config folders), from Settings.
    pub profiles: Vec<Profile>,
    /// Your own prompt snippets (Settings), shown with the built-in ones.
    pub snippets: Vec<Snippet>,
    /// Files of each worktree for the attach picker (refreshed every few seconds).
    files: HashMap<PathBuf, (Instant, Vec<String>)>,
    /// Several runs were just started: the app shows the board instead of one chat.
    pub show_board: bool,
    /// Workspace setup per repository (copy files, install, run, test).
    pub repo_cfg: HashMap<PathBuf, workspace::RepoCfg>,
    /// Tasks written down for later (the board's "To do" column).
    pub drafts: Vec<Draft>,
    /// The workspace-setup dialog: (repository, settings being edited).
    ws_dialog: Option<(PathBuf, workspace::RepoCfg)>,
    /// Restore confirmation: (chat, checkpoint index).
    restore_ask: Option<(u64, usize)>,
    /// Things for the app to do that came out of `poll` (auto PR …).
    pending: Vec<TaskAction>,
    new_task: Option<NewTask>,
    ctx: egui::Context,
    /// Toasts for the app: (text, ok, the chat it's about — a notification click opens it).
    notes: Vec<(String, bool, Option<u64>)>,
    /// A task created this frame that the app should show.
    pub opened: Option<(PathBuf, u64)>,
    /// Where agents' worktrees go (`<app data>/worktrees`).
    worktree_root: PathBuf,
    /// Which agent CLIs are installed, and where (re-checked every few seconds while shown).
    installed: Option<(Instant, Installed)>,
    /// The Sign in window (`signin.rs`).
    signin: Option<signin::Flow>,
    /// Scheduled agent runs (`automations.rs`).
    pub auto: automations::Automations,
    /// Branch name for the next chat of an issue (Linear's `branchName`, `remote.rs`).
    branch_hint: Option<remote::BranchHint>,
    /// What chats linked to ClickUp tasks reported (`tasklinks.rs`), for the app.
    link_events: Vec<crate::clickup::ChatEvent>,
}

impl Agents {
    pub fn new(
        ctx: &egui::Context,
        saved: Vec<SavedTask>,
        last_kind: Option<AgentKind>,
        profiles: Vec<Profile>,
        snippets: Vec<Snippet>,
        repo_cfg: HashMap<PathBuf, workspace::RepoCfg>,
        drafts: Vec<Draft>,
    ) -> Self {
        let next_id = saved.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let tasks = saved
            .into_iter()
            .map(|t| {
                let mut log = t.log;
                // chats from before 0.6.5 kept "Not logged in · Please run /login" as an answer
                workbench::model::upgrade_sign_in_lines(&mut log);
                let status = match t.status {
                    Status::Running => {
                        log.push(Line::new(
                            Role::Info,
                            "FoxLayers was closed while the agent was working — send a message to carry on.".into(),
                        ));
                        Status::Stopped
                    }
                    s => s,
                };
                let worktree_ready = t.worktree.exists();
                let mut envs = profile_env(&profiles, t.profile.as_deref(), t.kind);
                envs.extend(workspace::env(&t.repo, &t.worktree, t.id));
                let test_cmd = repo_cfg.get(&t.repo).map(|c| c.test.clone()).unwrap_or_default();
                let run_cmd = repo_cfg.get(&t.repo).map(|c| c.run.clone()).unwrap_or_default();
                let mut task = Task {
                    id: t.id,
                    kind: t.kind,
                    title: t.title,
                    repo: t.repo,
                    worktree: t.worktree,
                    branch: t.branch,
                    base: t.base,
                    run_commands: t.run_commands,
                    status,
                    session: t.session,
                    log,
                    cost: t.cost,
                    changes: (0, 0),
                    worktree_ready,
                    queue: VecDeque::new(),
                    input: String::new(),
                    started: None,
                    runner: None,
                    pane: if t.mode == StartMode::Terminal { Pane::Terminal } else { Pane::Chat },
                    run: crate::runner::RunPanel::embedded(envs.clone()),
                    model: t.model,
                    plan: t.plan,
                    profile: t.profile,
                    envs,
                    group: t.group,
                    review: Default::default(),
                    renaming: None,
                    mode: t.mode,
                    launch: None,
                    creating: None,
                    x: Extra {
                        checkpoints: t.checkpoints,
                        auto_test: t.auto_test,
                        auto_pr: t.auto_pr,
                        pr_opened: t.pr_opened,
                        pr_base: t.pr_base,
                        pr_ready: t.pr_ready,
                        land: t.land,
                        merge_into: t.merge_into,
                        merge_push: t.merge_push,
                        finish_started: t.finish_started,
                        here: t.here,
                        here_start: t.here_start,
                        fork_from: t.fork_from,
                        push_to: t.push_to,
                        tokens: t.tokens,
                        panes: t.panes,
                        steps: steps::Steps::restore(t.steps),
                        links: t.clickup,
                        run_cmd,
                        test_cmd,
                        allow: t.allow,
                        context: t.context,
                        effort: t.effort,
                        resume_at: t.resume_at,
                        ended_at: t.ended_at,
                        ..Default::default()
                    },
                };
                task.refresh_changes();
                task
            })
            .collect();
        Self {
            tasks,
            next_id,
            last_kind: last_kind.unwrap_or(AgentKind::Claude),
            last_mode: StartMode::Chat,
            last_models: Vec::new(),
            profiles,
            snippets,
            files: HashMap::new(),
            show_board: false,
            repo_cfg,
            drafts,
            ws_dialog: None,
            restore_ask: None,
            pending: Vec::new(),
            new_task: None,
            ctx: ctx.clone(),
            notes: Vec::new(),
            opened: None,
            installed: None,
            signin: None,
            auto: Default::default(),
            branch_hint: None,
            link_events: Vec::new(),
            worktree_root: eframe::storage_dir(crate::DATA_DIR)
                .unwrap_or_else(std::env::temp_dir)
                .join("worktrees"),
        }
    }

    pub fn saved(&self) -> Vec<SavedTask> {
        self.tasks
            .iter()
            .map(|t| SavedTask {
                id: t.id,
                kind: t.kind,
                title: t.title.clone(),
                repo: t.repo.clone(),
                worktree: t.worktree.clone(),
                branch: t.branch.clone(),
                base: t.base.clone(),
                run_commands: t.run_commands,
                status: t.status,
                session: t.session.clone(),
                log: t.log[t.log.len().saturating_sub(SAVED_LOG)..].to_vec(),
                cost: t.cost,
                mode: t.mode,
                model: t.model.clone(),
                plan: t.plan,
                profile: t.profile.clone(),
                group: t.group,
                checkpoints: t.x.checkpoints[t.x.checkpoints.len().saturating_sub(40)..].to_vec(),
                auto_test: t.x.auto_test,
                auto_pr: t.x.auto_pr,
                pr_opened: t.x.pr_opened,
                pr_base: t.x.pr_base.clone(),
                pr_ready: t.x.pr_ready,
                land: t.x.land.clone(),
                merge_into: t.x.merge_into.clone(),
                merge_push: t.x.merge_push,
                finish_started: t.x.finish_started,
                here: t.x.here,
                here_start: t.x.here_start.clone(),
                fork_from: t.x.fork_from.clone(),
                push_to: t.x.push_to.clone(),
                tokens: t.x.tokens,
                panes: t.x.panes.clone(),
                steps: t.x.steps.todo.clone(),
                clickup: t.x.links.clone(),
                allow: t.x.allow.clone(),
                context: t.x.context,
                effort: t.x.effort.clone(),
                resume_at: t.x.resume_at.clone(),
                ended_at: t.x.ended_at,
            })
            .collect()
    }

    pub fn any_running(&self) -> bool {
        if self
            .tasks
            .iter()
            .any(|t| t.x.reviewer.is_some() || t.x.testing.is_some())
        {
            return true;
        }
        self.tasks.iter().any(|t| t.runner.is_some())
    }

    /// Every chat of every repository: (repository, row), newest first.
    pub fn all_rows(&self) -> Vec<(PathBuf, RowInfo)> {
        self.tasks
            .iter()
            .rev()
            .map(|t| {
                (
                    t.repo.clone(),
                    RowInfo {
                        id: t.id,
                        title: t.title.clone(),
                        status: t.row_status(),
                        kind: t.kind,
                        queued: t.queue.len(),
                        terminal: t.mode == StartMode::Terminal,
                        needs: t.needs_you(),
                    },
                )
            })
            .collect()
    }

    pub fn has(&self, id: u64) -> bool {
        self.tasks.iter().any(|t| t.id == id)
    }

    /// Show a chat's Preview tab, on `url` when given (the menu bar's / a demo's request).
    /// `url` may be a file of the chat's copy (`site/index.html`): shown live.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn show_preview(&mut self, id: u64, url: Option<String>) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.pane = Pane::Preview;
            if let Some(mut u) = url {
                if !u.contains("://") && t.worktree.join(&u).exists() {
                    if let Ok(live) = workbench::preview::live_url(&t.worktree, &u) {
                        u = live;
                    }
                }
                t.x.wb.preview.input = workbench::preview::shown(&u);
                t.x.wb.preview.url = u;
            }
        }
    }

    /// Start renaming a chat (its title becomes a text field in its header).
    pub fn start_rename(&mut self, id: u64) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.renaming = Some(t.title.clone());
        }
    }

    /// Show a chat's PR & CI tab.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn show_pr(&mut self, id: u64) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.pane = Pane::Pr;
        }
    }

    /// A chat's branch and whether it works right in the project's folder.
    pub fn branch_of(&self, id: u64) -> Option<(String, bool)> {
        self.tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.branch.clone(), t.worktree == t.repo))
    }

    /// A chat's title (None = no such chat).
    pub fn title_of(&self, id: u64) -> Option<String> {
        self.tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.clone())
    }

    /// The chat's message box ends with `#…`: its task menu wants the tasks.
    pub fn wants_tasks(&self, id: u64) -> bool {
        self.tasks
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| workbench::model::trailing(&t.input, '#').is_some())
    }

    fn installed(&mut self) -> Vec<(AgentKind, bool)> {
        let stale = self
            .installed
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(5));
        if stale {
            let found = AgentKind::all().iter().map(|k| (*k, k.find())).collect();
            self.installed = Some((Instant::now(), found));
        }
        self.installed
            .as_ref()
            .map(|(_, v)| v.iter().map(|(k, e)| (*k, e.is_some())).collect())
            .unwrap_or_default()
    }

    /// Where `kind`'s CLI is (cached with `installed`).
    pub fn exe_path(&mut self, kind: AgentKind) -> Option<PathBuf> {
        self.exe_of(kind)
    }

    fn exe_of(&mut self, kind: AgentKind) -> Option<PathBuf> {
        self.installed();
        self.installed
            .as_ref()
            .and_then(|(_, v)| v.iter().find(|(k, _)| *k == kind))
            .and_then(|(_, e)| e.clone())
    }

    /// The profile new `kind` chats use when none is picked (Settings → Profiles → Default, or
    /// "Use this sign-in").
    pub fn default_profile(&self, kind: AgentKind) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.kind == kind && p.default)
    }

    /// Is `kind` signed in with the settings new chats use? (`Unknown` when it can't tell or
    /// isn't installed; never blocks.)
    pub fn signin_state(&mut self, kind: AgentKind, ctx: &egui::Context) -> signin::State {
        let Some(exe) = self.exe_of(kind) else {
            return signin::State::Unknown;
        };
        let envs = self
            .default_profile(kind)
            .map(Profile::env)
            .unwrap_or_default();
        signin::state(kind, &exe, &envs, ctx)
    }

    /// Installed agents that aren't signed in with the settings new chats use (New chat, Home).
    pub fn signed_out(&mut self, ctx: &egui::Context) -> Vec<AgentKind> {
        self.installed()
            .into_iter()
            .filter(|(k, ok)| {
                *ok && clis::auth(*k).is_some() && self.signin_state(*k, ctx) == signin::State::Out
            })
            .map(|(k, _)| k)
            .collect()
    }

    /// The Sign in window for `kind` — for a chat (its settings; it sends its message again
    /// once signed in), a profile, or the settings new chats use.
    pub fn open_signin(
        &mut self,
        kind: AgentKind,
        chat: Option<u64>,
        profile: Option<&str>,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let (exe, envs, place) = match chat.and_then(|id| self.tasks.iter().find(|t| t.id == id)) {
            Some(t) => (
                t.exe(),
                t.envs.clone(),
                signin::place_of(t.kind, t.profile.as_deref()),
            ),
            None => {
                let p = match profile {
                    Some(n) => self.profiles.iter().find(|p| p.kind == kind && p.name == n),
                    None => self.default_profile(kind),
                };
                let (envs, name) = p
                    .map(|p| (p.env(), Some(p.name.clone())))
                    .unwrap_or_default();
                (
                    self.exe_of(kind),
                    envs,
                    signin::place_of(kind, name.as_deref()),
                )
            }
        };
        let exe = exe.ok_or_else(|| format!("{} isn't installed", kind.name()))?;
        if clis::auth(kind).is_none() {
            return Err(format!(
                "{} signs in from its own interface: start a chat in Terminal mode and type /login",
                kind.name()
            ));
        }
        self.signin = Some(signin::Flow::start(kind, &exe, envs, place, chat, ctx));
        Ok(())
    }

    /// Run `kind` with the settings in `found` (a sign-in already on this computer): a profile
    /// for that folder (made if needed) becomes the default for new chats, and `chat` switches
    /// to it and sends its message again.
    pub fn use_signin(
        &mut self,
        kind: AgentKind,
        found: &signin::Found,
        chat: Option<u64>,
        ctx: &egui::Context,
    ) {
        let mut v = self.profiles.clone();
        let name = if found.dir.is_empty() {
            None
        } else {
            let existing = v
                .iter()
                .find(|p| p.kind == kind && p.dir.display().to_string() == found.dir)
                .map(|p| p.name.clone());
            Some(existing.unwrap_or_else(|| {
                let taken: Vec<String> = v
                    .iter()
                    .filter(|p| p.kind == kind)
                    .map(|p| p.name.clone())
                    .collect();
                let name = signin::profile_name(found, &taken);
                v.push(Profile {
                    name: name.clone(),
                    kind,
                    dir: PathBuf::from(&found.dir),
                    default: false,
                });
                name
            }))
        };
        for p in v.iter_mut().filter(|p| p.kind == kind) {
            p.default = Some(&p.name) == name.as_ref();
        }
        let place = signin::place_of(kind, name.as_deref());
        if let Some(t) = chat.and_then(|id| self.tasks.iter_mut().find(|t| t.id == id)) {
            if t.profile != name {
                // another settings folder: its sessions aren't there
                let had_turns = t.session.is_some();
                t.profile = name.clone();
                t.session = None;
                t.x.session_before = None;
                t.push(
                    Role::Info,
                    if had_turns {
                        format!("This chat now runs {} with {place} — the agent starts a fresh conversation (it can't see the earlier one).", kind.name())
                    } else {
                        format!("This chat now runs {} with {place}.", kind.name())
                    },
                );
            }
        }
        self.set_profiles(v);
        self.notes
            .push((format!("New {} chats use {place}", kind.name()), true, None));
        if let Some(t) = chat.and_then(|id| self.tasks.iter_mut().find(|t| t.id == id)) {
            t.resend_after_sign_in(ctx);
        }
    }

    /// Signed in from a chat's card or `/login`: send its message again.
    fn after_sign_in(&mut self, chat: u64, ctx: &egui::Context) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == chat) {
            t.resend_after_sign_in(ctx);
        }
    }

    fn signin_dialog(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.signin else {
            return;
        };
        let (kind, chat) = (f.kind, f.chat);
        let current = chat
            .and_then(|id| self.tasks.iter().find(|t| t.id == id))
            .map(|t| signin::config_of(t.kind, &t.envs))
            .unwrap_or_else(|| {
                self.default_profile(kind)
                    .map(|p| p.dir.display().to_string())
                    .unwrap_or_default()
            });
        let others = match self.exe_of(kind) {
            Some(exe) => signin::found(kind, &exe, &self.profiles, &current, ctx),
            None => Vec::new(),
        };
        let Some(f) = &mut self.signin else {
            return;
        };
        match f.ui(ctx, &others) {
            signin::FlowOut::Nothing => {}
            signin::FlowOut::Close => self.signin = None,
            signin::FlowOut::SignedIn => {
                self.signin = None;
                if let Some(id) = chat {
                    self.after_sign_in(id, ctx);
                }
            }
            signin::FlowOut::Use(found) => {
                self.signin = None;
                self.use_signin(kind, &found, chat, ctx);
            }
        }
    }

    /// The Agents view when no chat is open. Returns true when "New chat" is clicked.
    pub fn empty_view(&mut self, ui: &mut egui::Ui) -> bool {
        let installed = self.installed();
        let mut clicked = false;
        egui::CentralPanel::default().show(ui, |ui| {
            let p = pal(ui);
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.18).max(20.0));
                ui.label(RichText::new("✨").size(40.0).color(p.accent_hover));
                ui.add_space(4.0);
                ui.label(RichText::new("AI agents").size(22.0).strong().color(p.text_strong));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Give a coding task to an agent and chat with it while it works.\nIt uses its own copy of this repository — review its changes, then merge or discard.")
                        .color(p.subtext),
                );
                ui.add_space(16.0);
                let any = installed.iter().any(|(_, ok)| *ok);
                ui.horizontal(|ui| {
                    let w = 330.0;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    if theme::primary_button(ui, "💬  New chat", any).clicked() {
                        self.last_mode = StartMode::Chat;
                        clicked = true;
                    }
                    if ui
                        .add_enabled(any, egui::Button::new("⌨  New terminal session").min_size(vec2(0.0, 28.0)))
                        .on_hover_text("The agent's own full-screen interface, in its own copy of the repository")
                        .clicked()
                    {
                        self.last_mode = StartMode::Terminal;
                        clicked = true;
                    }
                });
                ui.add_space(18.0);
                // the agents, installed first, in centred rows
                clis::agent_cards(ui, &installed);
                if !installed.iter().any(|(_, ok)| *ok) {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Install one of these command-line agents, then come back here.")
                            .small()
                            .color(p.faint),
                    );
                }
            });
        });
        clicked
    }

    /// The page shown when no chat is open: a Kanban of this repository's chats (To do →
    /// Working → Needs you → Review → Done, like Vibe Kanban), with runs of the same task
    /// compared side by side on top. Falls back to the intro when there's nothing yet.
    pub fn board(&mut self, ui: &mut egui::Ui, repo: &Path) -> Vec<BoardAction> {
        if automations::page_open(ui.ctx()) {
            automations::page(self, ui, repo);
            return Vec::new();
        }
        let mut out = Vec::new();
        let has_drafts = self.drafts.iter().any(|d| d.repo == repo);
        if !self.tasks.iter().any(|t| t.repo == repo) && !has_drafts {
            if self.empty_view(ui) {
                out.push(BoardAction::New);
            }
            return out;
        }
        let installed = self.installed().iter().any(|(_, ok)| *ok);
        let mut start_draft = None;
        let mut edit_draft = None;
        let mut drop_draft = None;
        let mut clear_done: Option<Vec<u64>> = None;
        let mut workspace = false;
        egui::CentralPanel::default()
            .frame(theme::panel(pal(ui).base, 28, 4))
            .show(ui, |ui| {
                use crate::look::{self, Kind};
                let p = pal(ui);
                let mine: Vec<&Task> = self.tasks.iter().rev().filter(|t| t.repo == repo).collect();
                let running = mine.iter().filter(|t| t.runner.is_some()).count();
                let cost: f64 = mine.iter().map(|t| t.cost).sum();
                let mut info = match mine.len() {
                    1 => "1 chat".to_string(),
                    n => format!("{n} chats"),
                };
                if running > 0 {
                    info.push_str(&format!(" · {running} working"));
                }
                if cost > 0.0 {
                    info.push_str(&format!(" · ≈ ${cost:.2} at API prices"));
                }
                let name = repo.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.add_space(14.0);
                look::page_header(ui, &format!("AI · {name}"), "Board", &info, |ui| {
                    if look::button(ui, "spark", "New chat", Kind::Primary, false, installed).clicked() {
                        self.last_mode = StartMode::Chat;
                        out.push(BoardAction::New);
                    }
                    if look::button(ui, "term", "Terminal session", Kind::Secondary, false, installed)
                        .on_hover_text("An agent in a terminal, in its own copy")
                        .clicked()
                    {
                        self.last_mode = StartMode::Terminal;
                        out.push(BoardAction::New);
                    }
                    if look::button(ui, "gauge", "", Kind::Secondary, false, true).on_hover_text("Usage — tokens, cost and plan limits of your agents").clicked() {
                        crate::usage::request_open();
                    }
                    if look::button(ui, "sliders", "", Kind::Secondary, false, true).on_hover_text("Workspace — files to copy, install, run and test commands for every agent copy").clicked() {
                        workspace = true;
                    }
                    if look::button(ui, "file", "", Kind::Secondary, false, true).on_hover_text("Instructions — CLAUDE.md / AGENTS.md: what every agent should know about this project").clicked() {
                        out.push(BoardAction::Act(instructions_action(repo)));
                    }
                });
                ui.add_space(16.0);
                egui::ScrollArea::vertical().id_salt("agent_board").auto_shrink(false).show(ui, |ui| {
                    // runs of one task, side by side
                    let mut seen = std::collections::HashSet::new();
                    for t in &mine {
                        let Some(g) = t.group else { continue };
                        if !seen.insert(g) {
                            continue;
                        }
                        let mut runs: Vec<&&Task> = mine.iter().filter(|x| x.group == Some(g)).collect();
                        if runs.iter().all(|x| x.status == Status::Merged) {
                            continue;
                        }
                        runs.sort_by_key(|x| x.id);
                        let title = runs[0].title.split(" · ").next().unwrap_or(&runs[0].title).to_string();
                        ui.label(RichText::new(format!("COMPARE · {title}")).small().strong().color(p.faint));
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                            for t in runs {
                                board_card(ui, t, true, 250.0, &mut out);
                            }
                        });
                        ui.add_space(14.0);
                    }
                    // the Kanban of single chats
                    let singles: Vec<&&Task> = mine.iter().filter(|t| t.group.is_none()).collect();
                    let column = |t: &Task| -> usize {
                        let (f, c) = t.changes;
                        if t.status == Status::Merged {
                            4
                        } else if let Some(c) = t.hook_column() {
                            c
                        } else if t.runner.is_some() || t.creating.is_some() || t.x.testing.is_some() {
                            1
                        } else if f + c > 0 && t.status != Status::Failed {
                            3
                        } else {
                            2
                        }
                    };
                    let drafts: Vec<Draft> = self.drafts.iter().filter(|d| d.repo == repo).cloned().collect();
                    let names = ["TO DO", "WORKING", "NEEDS YOU", "REVIEW", "DONE"];
                    let tips = [
                        "Tasks saved for later",
                        "Agents at work",
                        "Waiting for your reply, or stopped",
                        "Finished with changes — review, merge or open a PR",
                        "Merged",
                    ];
                    let gap = 10.0;
                    let col_w = ((ui.available_width() - gap * 4.0) / 5.0).max(190.0);
                    egui::ScrollArea::horizontal().id_salt("agent_kanban").show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (ci, name) in names.iter().enumerate() {
                                let cards: Vec<&&&Task> = singles.iter().filter(|t| column(t) == ci).collect();
                                let n = if ci == 0 { drafts.len() } else { cards.len() };
                                ui.allocate_ui_with_layout(vec2(col_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                    ui.set_width(col_w);
                                    egui::Frame::new()
                                        .fill(if p.dark { theme::alpha(p.crust, 0.6) } else { p.mantle })
                                        .stroke(egui::Stroke::new(1.0, p.border))
                                        .corner_radius(12.0)
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.set_width(col_w - 16.0);
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(*name).small().strong().color(p.subtext)).on_hover_text(tips[ci]);
                                                ui.label(RichText::new(n.to_string()).small().color(p.faint));
                                                // merged ones: off the list in one go
                                                if ci == 4 && n > 0 {
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                        if ui
                                                            .small_button("Clear")
                                                            .on_hover_text("Take the merged chats off the list — their work is merged; ⌘K still finds them")
                                                            .clicked()
                                                        {
                                                            clear_done = Some(cards.iter().map(|t| t.id).collect());
                                                        }
                                                    });
                                                }
                                            });
                                            ui.add_space(4.0);
                                            ui.spacing_mut().item_spacing.y = 8.0;
                                            if ci == 0 {
                                                for d in &drafts {
                                                    draft_card(ui, d, col_w - 16.0, &mut start_draft, &mut edit_draft, &mut drop_draft);
                                                }
                                                if ui.add_sized([col_w - 16.0, 28.0], egui::Button::new("✚ Add task")).on_hover_text("Write a task now, start it later").clicked() {
                                                    self.last_mode = StartMode::Chat;
                                                    out.push(BoardAction::New);
                                                }
                                            } else {
                                                for t in cards {
                                                    board_card(ui, t, false, col_w - 16.0, &mut out);
                                                }
                                                if n == 0 {
                                                    ui.label(RichText::new("—").color(p.faint));
                                                }
                                            }
                                        });
                                });
                            }
                        });
                    });
                });
            });
        if workspace {
            self.open_workspace_dialog(repo);
        }
        if let Some(id) = start_draft {
            self.start_draft(id);
        }
        if let Some(id) = edit_draft {
            self.edit_draft(id);
        }
        if let Some(id) = drop_draft {
            self.drafts.retain(|d| d.id != id);
        }
        if let Some(ids) = clear_done {
            out.extend(self.remove_done_action(&ids).map(BoardAction::Act));
        }
        out
    }

    /// Save a repository's workspace setup (chats of that repository pick it up).
    pub fn set_repo_cfg(&mut self, repo: &Path, cfg: workspace::RepoCfg) {
        for t in self.tasks.iter_mut().filter(|t| t.repo == repo) {
            t.x.test_cmd = cfg.test.clone();
            t.x.run_cmd = cfg.run.clone();
        }
        self.repo_cfg.insert(repo.to_path_buf(), cfg);
    }

    pub fn open_workspace_dialog(&mut self, repo: &Path) {
        self.ws_dialog = Some((repo.to_path_buf(), self.repo_cfg(repo)));
    }

    /// Fork chat: a new chat that starts from this one's files right now (its own copy and
    /// branch) and — with Claude Code — its conversation.
    pub fn fork(&mut self, id: u64) -> Result<u64, String> {
        let src = self
            .tasks
            .iter()
            .find(|t| t.id == id)
            .ok_or("The chat is gone")?;
        if !src.worktree_ready {
            return Err("Nothing to fork yet — send the first message".into());
        }
        let cp = checkpoint::take(
            &src.worktree,
            &src.ref_base(),
            src.x.checkpoints.len(),
            src.log.len(),
        )?;
        let new_id = self.next_id;
        let slug = slug(&format!("fork {}", src.title), new_id);
        let wt = src
            .worktree
            .parent()
            .map(|p| p.join(&slug))
            .ok_or("bad worktree path")?;
        let branch = format!("agent/{slug}");
        let run = |dir: &Path, args: &[&str]| {
            let out = git::run_git(
                dir,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            if out.ok {
                Ok(())
            } else {
                Err(out.text)
            }
        };
        run(
            &src.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                &wt.display().to_string(),
                &cp.snapshot,
            ],
        )?;
        // the snapshot commit holds the uncommitted work: make it uncommitted again
        run(&wt, &["reset", "-q", "--soft", "HEAD~1"])?;
        run(&wt, &["reset", "-q"])?;
        self.next_id += 1;
        let cfg = self.repo_cfg(&src.repo);
        let mut envs = profile_env(&self.profiles, src.profile.as_deref(), src.kind);
        envs.extend(workspace::env(&src.repo, &wt, new_id));
        let mut log = src.log.clone();
        let same_session = src.kind == AgentKind::Claude && src.session.is_some();
        log.push(Line::new(
            Role::Info,
            if same_session {
                format!(
                    "Forked from “{}” — same conversation, its own copy of the files.",
                    src.title
                )
            } else {
                format!(
                    "Forked from “{}” — its own copy of the files; {} starts a new conversation.",
                    src.title,
                    src.kind.name()
                )
            },
        ));
        let t = Task {
            id: new_id,
            kind: src.kind,
            title: format!("{} (fork)", src.title),
            repo: src.repo.clone(),
            worktree: wt,
            branch,
            base: src.base.clone(),
            run_commands: src.run_commands,
            status: Status::Idle,
            session: None,
            log,
            cost: 0.0,
            changes: (0, 0),
            worktree_ready: true,
            queue: VecDeque::new(),
            input: String::new(),
            started: None,
            runner: None,
            pane: Pane::Chat,
            run: crate::runner::RunPanel::embedded(envs.clone()),
            model: src.model.clone(),
            plan: src.plan,
            profile: src.profile.clone(),
            envs,
            group: src.group,
            review: Default::default(),
            renaming: None,
            mode: StartMode::Chat,
            launch: None,
            creating: None,
            x: Extra {
                exe: src.x.exe.clone(),
                fork_from: same_session.then(|| src.session.clone()).flatten(),
                test_cmd: cfg.test.clone(),
                run_cmd: cfg.run.clone(),
                auto_test: src.x.auto_test,
                setup: Some(workspace::Setup {
                    root: src.repo.clone(),
                    copy: cfg.copy.clone(),
                    cmd: cfg.setup.clone(),
                }),
                ..Default::default()
            },
        };
        let mut t = t;
        t.refresh_changes();
        self.tasks.push(t);
        Ok(new_id)
    }

    /// Plan → parallel agents: one chat per step of a plan (like Kiro's task waves).
    pub fn fan_out(&mut self, id: u64, steps: Vec<String>) -> usize {
        let Some(src) = self.tasks.iter().find(|t| t.id == id) else {
            return 0;
        };
        let goal = src
            .log
            .iter()
            .find(|l| l.role == Role::You)
            .map(|l| l.text.clone())
            .unwrap_or_default();
        let plan = steps
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let (repo, base, kind, model, profile) = (
            src.repo.clone(),
            src.base.clone(),
            src.kind,
            src.model.clone(),
            src.profile.clone(),
        );
        let name = repo
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let Some(exe) = src.exe() else {
            return 0;
        };
        let mut group = None;
        let mut n = 0;
        for (i, step) in steps.iter().enumerate() {
            let prompt = format!(
                "Overall goal:\n{goal}\n\nThe plan:\n{plan}\n\nYou do step {} only: {step}\nOther agents do the other steps in parallel, so stay inside your step and keep changes small.",
                i + 1
            );
            let f = NewTask {
                here: false,
                repo: repo.clone(),
                repo_name: name.clone(),
                base: base.clone(),
                prompt,
                kind,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: true,
                model: model.clone(),
                plan: false,
                profile: profile.clone(),
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            };
            let new = self.create(f, exe.clone());
            let g = *group.get_or_insert(new);
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == new) {
                t.group = Some(g);
                t.title = format!("Step {} · {}", i + 1, first_line(step, 50));
            }
            n += 1;
        }
        if n > 0 {
            self.show_board = true;
            self.opened = Some((repo, group.unwrap_or(id)));
        }
        n
    }

    /// The agent's copy was restored to a checkpoint.
    pub fn restored(&mut self, id: u64, note: String) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.push(Role::Info, format!("↶ {note}"));
            t.x.pending_note = Some(format!(
                "Note: {note} Continue from the files as they are now."
            ));
            t.refresh_changes();
            t.review.invalidate();
        }
    }

    /// New profile list from Settings; chats re-read their profile's environment.
    pub fn set_profiles(&mut self, profiles: Vec<Profile>) {
        self.profiles = profiles;
        for t in &mut self.tasks {
            t.envs = profile_env(&self.profiles, t.profile.as_deref(), t.kind);
            t.envs.extend(workspace::env(&t.repo, &t.worktree, t.id));
            t.run.envs = t.envs.clone();
        }
    }

    /// The merged chats of a project.
    pub fn done_ids(&self, repo: &Path) -> Vec<u64> {
        self.tasks
            .iter()
            .filter(|t| t.status == Status::Merged && crate::shell::model::same(&t.repo, repo))
            .map(|t| t.id)
            .collect()
    }

    /// Delete a chat (the sidebar's Delete chat): straight away when nothing would be lost — it
    /// works right in the project's folder, its copy is gone, or it's merged / has no commits
    /// and nothing uncommitted (the conversation stays in the archive, ⌘K finds it) —, else the
    /// Discard question (work that isn't merged would go). Running chats always ask.
    pub fn delete_action(&self, id: u64) -> Option<TaskAction> {
        let t = self.tasks.iter().find(|t| t.id == id)?;
        let idle = t.runner.is_none() && t.creating.is_none();
        let copy = t.worktree != t.repo && t.worktree.exists();
        let nothing_lost = (t.status == Status::Merged || t.changes.1 == 0) && t.uncommitted() == 0;
        if idle && copy && nothing_lost {
            return Some(TaskAction::RemoveDone(vec![(
                t.id,
                t.repo.clone(),
                t.worktree.clone(),
                t.branch.clone(),
            )]));
        }
        self.ws_action(id, overview::WsAct::Discard)
    }

    /// Take merged chats off the list (`ids`): only the ones whose copy has nothing left that
    /// isn't merged — the others stay. None = none to remove.
    pub fn remove_done_action(&self, ids: &[u64]) -> Option<TaskAction> {
        let list: Vec<(u64, PathBuf, PathBuf, String)> = self
            .tasks
            .iter()
            .filter(|t| ids.contains(&t.id) && t.status == Status::Merged)
            .filter(|t| t.runner.is_none())
            .filter(|t| t.worktree == t.repo || !t.worktree.exists() || t.uncommitted() == 0)
            .map(|t| (t.id, t.repo.clone(), t.worktree.clone(), t.branch.clone()))
            .collect();
        (!list.is_empty()).then_some(TaskAction::RemoveDone(list))
    }

    pub fn mark_merged(&mut self, id: u64) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.status = Status::Merged;
            t.log.push(Line::new(
                Role::Info,
                format!("Merged {} into {}.", t.branch, t.base),
            ));
            t.refresh_changes();
        }
    }

    /// The finish ran (`TaskAction::Finish`): `target` has the agent's commits now (`ok` =
    /// everything went, else `text` says what didn't — e.g. the push).
    pub fn mark_finished(&mut self, id: u64, target: Option<&str>, ok: bool, text: &str) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if let Some(target) = target {
            t.status = Status::Merged;
            t.log.push(Line::new(
                Role::Info,
                format!("✔ The work is on {target} now."),
            ));
        }
        if !ok {
            t.log.push(Line::new(
                Role::Error,
                if target.is_some() {
                    text.to_string()
                } else {
                    format!(
                        "{text}\nNothing was merged — bring it in yourself with Review & merge."
                    )
                },
            ));
        }
        t.refresh_changes();
    }

    pub fn remove(&mut self, id: u64) {
        // a discarded chat stays searchable (`archive.rs`)
        archive::keep(self, id);
        if let Some(t) = self.tasks.iter().find(|t| t.id == id) {
            // the checkpoints of a discarded chat can go
            let mut all = t.x.checkpoints.clone();
            all.extend(t.x.undo.clone());
            checkpoint::forget(&t.repo, &all);
        }
        if let Some(i) = self.tasks.iter().position(|t| t.id == id) {
            let mut t = self.tasks.remove(i);
            t.stop();
        }
    }

    // ------------------------------------------------------------------ new task dialog

    /// New chat that works on an existing branch of the remote and pushes back onto it.
    pub fn open_new_on(&mut self, repo: &Path, repo_name: &str, prompt: &str, target: PushTarget) {
        let base = format!("{}/{}", target.remote, target.branch);
        self.open_new(repo, repo_name, &base, prompt);
        if let Some(f) = &mut self.new_task {
            f.auto_pr = false;
            f.target = Some(target);
        }
    }

    /// The New chat dialog that's open works right in the project's folder (or in a copy).
    pub fn set_new_here(&mut self, here: bool) {
        if let Some(f) = &mut self.new_task {
            f.here = here;
        }
    }

    /// Open the "New agent chat" dialog (`prompt` prefills the first message).
    pub fn open_new(&mut self, repo: &Path, repo_name: &str, base: &str, prompt: &str) {
        let installed: Vec<_> = AgentKind::all().iter().map(|k| (*k, k.find())).collect();
        let kind = if installed
            .iter()
            .any(|(k, p)| *k == self.last_kind && p.is_some())
        {
            self.last_kind
        } else {
            installed
                .iter()
                .find(|(_, p)| p.is_some())
                .map(|(k, _)| *k)
                .unwrap_or(self.last_kind)
        };
        self.new_task = Some(NewTask {
            here: false,
            repo: repo.to_path_buf(),
            repo_name: repo_name.to_string(),
            base: base.to_string(),
            prompt: prompt.to_string(),
            kind,
            also: Vec::new(),
            copies: 1,
            mode: self.last_mode,
            run_commands: true,
            model: last_model(&self.last_models, kind),
            plan: false,
            profile: None,
            // "Ask an agent" on an issue: hand back a pull request
            auto_pr: prompt.starts_with("Resolve GitHub issue #"),
            installed,
            focus: true,
            target: None,
        });
    }

    pub fn dialog_ui(&mut self, ctx: &egui::Context) {
        self.signin_dialog(ctx);
        // a dialog's backdrop would cover the Sign in window: they wait (keeping what was typed)
        if self.signin.is_none() {
            self.restore_dialog(ctx);
            self.new_chat_dialog(ctx);
            self.workspace_dialog(ctx);
        }
    }

    fn new_chat_dialog(&mut self, ctx: &egui::Context) {
        let cfg = self.new_task.as_ref().map(|f| self.repo_cfg(&f.repo));
        let Some(f) = &mut self.new_task else {
            return;
        };
        let cfg = cfg.unwrap_or_default();
        let mut close = false;
        let mut start = false;
        let mut save = false;
        let mut edit_ws = false;
        let mut sign_in: Option<(AgentKind, Option<String>)> = None;
        let last_models = &self.last_models;
        egui::Modal::new(egui::Id::unique("agent_new_task")).show(ctx, |ui| {
            ui.set_width(560.0);
            let p = pal(ui);
            ui.horizontal(|ui| {
                ui.label(RichText::new("✨").size(24.0).color(p.accent_hover));
                ui.vertical(|ui| {
                    ui.label(RichText::new("New agent chat").size(18.0).strong().color(p.text_strong));
                    // the folder's branch, read now and then (not every frame)
                    let head = if f.here {
                        let id = egui::Id::unique(("new_chat_here_head", &f.repo));
                        let now = ui.input(|i| i.time);
                        match ui.data(|d| d.get_temp::<(f64, String)>(id)) {
                            Some((at, h)) if now - at < 2.0 => h,
                            _ => {
                                let h = head_of(&f.repo).0;
                                ui.data_mut(|d| d.insert_temp(id, (now, h.clone())));
                                h
                            }
                        }
                    } else {
                        String::new()
                    };
                    ui.label(
                        RichText::new(if f.here {
                            format!("{} · right here, on {head}", f.repo_name)
                        } else {
                            format!("{} · starts from {}", f.repo_name, f.base)
                        })
                        .color(p.subtext),
                    );
                });
            });
            ui.add_space(10.0);
            // how to work with it: FoxLayers's chat, or the agent's own interface in a terminal
            let mut idx = usize::from(f.mode == StartMode::Terminal);
            if theme::segmented(ui, &["💬  Chat", "⌨  Terminal"], &mut idx) {
                f.mode = if idx == 1 { StartMode::Terminal } else { StartMode::Chat };
                f.focus = true;
            }
            ui.label(
                RichText::new(match f.mode {
                    StartMode::Chat => "Chat here: FoxLayers shows what it says, the files it edits and the commands it runs.",
                    StartMode::Terminal => "Open the agent's own full-screen interface in a terminal (slash commands, approvals, everything it can do).",
                })
                .small()
                .color(p.subtext),
            );
            ui.add_space(8.0);
            let profiles = &self.profiles;
            ui.horizontal_wrapped(|ui| {
                // installed agents (the rest are under "More agents")
                let picked = f.kind;
                for (k, path) in f.installed.iter().filter(|(k, p)| p.is_some() || *k == picked) {
                    let on = f.kind == *k || f.also.contains(k);
                    let label = if path.is_some() {
                        RichText::new(k.name())
                    } else {
                        RichText::new(format!("{} (not installed)", k.name())).color(p.faint)
                    };
                    let r = ui
                        .add_enabled(path.is_some(), egui::Button::selectable(on, label).min_size(vec2(0.0, 28.0)))
                        .on_hover_text(format!("{}-click to run several agents on the same task and compare", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" }));
                    if r.clicked() {
                        let multi = ui.input(|i| i.modifiers.command);
                        if !multi {
                            f.kind = *k;
                            f.also.clear();
                        } else if f.kind == *k {
                            if let Some(next) = f.also.first().copied() {
                                f.kind = next;
                                f.also.remove(0);
                            }
                        } else if let Some(i) = f.also.iter().position(|x| x == k) {
                            f.also.remove(i);
                        } else {
                            f.also.push(*k);
                        }
                        if f.also.contains(&f.kind) {
                            f.also.retain(|x| *x != f.kind);
                        }
                        f.model = last_model(last_models, f.kind);
                        f.profile = None;
                    }
                }
                clis::missing_menu(ui, &f.installed);
                ui.separator();
                ui.label(RichText::new("Runs").color(p.subtext));
                ui.add(egui::DragValue::new(&mut f.copies).range(1..=4).suffix(" ×"))
                    .on_hover_text("Run the same task several times (each in its own copy) and keep the best");
            });
            let total = (1 + f.also.len()) * f.copies;
            if total == 1 {
                ui.label(
                    RichText::new(format!(
                        "Tip: {}-click more agents (or raise Runs) to try the same task several ways and compare.",
                        if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" }
                    ))
                    .small()
                    .color(p.faint),
                );
            }
            if total > 1 {
                ui.label(
                    RichText::new(format!(
                        "{total} chats will start side by side, each in its own copy — compare them on the board, merge the best, discard the rest."
                    ))
                    .small()
                    .color(p.accent_hover),
                );
            }
            if f.also.is_empty() {
                ui.horizontal(|ui| {
                    let models = crate::prompts::models(f.kind);
                    egui::ComboBox::from_id_salt("new_chat_model")
                        .selected_text(
                            models
                                .iter()
                                .find(|m| m.0 == f.model)
                                .map(|m| format!("Model: {}", m.1))
                                .unwrap_or_else(|| format!("Model: {}", if f.model.is_empty() { "Default" } else { &f.model })),
                        )
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            for (v, label) in models {
                                ui.selectable_value(&mut f.model, v.to_string(), *label);
                            }
                            ui.separator();
                            ui.label(RichText::new("Other model id:").small().weak());
                            ui.text_edit_singleline(&mut f.model);
                        });
                    let mine: Vec<&Profile> = profiles.iter().filter(|x| x.kind == f.kind).collect();
                    if !mine.is_empty() {
                        let default = mine.iter().find(|x| x.default).map(|x| x.name.clone());
                        let default_label = match &default {
                            Some(n) => format!("Default ({n})"),
                            None => "Default profile".to_string(),
                        };
                        egui::ComboBox::from_id_salt("new_chat_profile")
                            .selected_text(f.profile.clone().map(|n| format!("Profile: {n}")).unwrap_or_else(|| default_label.clone()))
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut f.profile, None, default_label);
                                for pr in mine {
                                    ui.selectable_value(&mut f.profile, Some(pr.name.clone()), &pr.name);
                                }
                            });
                    }
                    ui.checkbox(&mut f.plan, "Plan first")
                        .on_hover_text("It proposes a plan and waits — untick Plan mode in the chat to let it work");
                });
            }
            let exe = f.installed.iter().find(|(k, _)| *k == f.kind).and_then(|(_, p)| p.clone());
            if exe.is_none() {
                clis::install_note(ui, f.kind);
            } else if let Some(e) = &exe {
                // not signed in with the settings it would use: say so before it starts
                let pname = f
                    .profile
                    .clone()
                    .or_else(|| profiles.iter().find(|x| x.kind == f.kind && x.default).map(|x| x.name.clone()));
                let envs = profile_env(profiles, pname.as_deref(), f.kind);
                if signin::state(f.kind, e, &envs, ctx) == signin::State::Out {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "⚠ {} isn't signed in with {} — it can't work until it is.",
                                f.kind.name(),
                                signin::place_of(f.kind, pname.as_deref())
                            ))
                            .color(pal(ui).orange),
                        );
                        if ui.button("Sign in…").clicked() {
                            sign_in = Some((f.kind, pname.clone()));
                        }
                    });
                }
            }
            ui.add_space(8.0);
            let r = ui.add(
                egui::TextEdit::multiline(&mut f.prompt)
                    .hint_text(match f.mode {
                        StartMode::Chat => "What should the agent do? (optional — leave empty to just open the chat and talk to it)",
                        StartMode::Terminal => "First message (optional) — or leave empty and type in the terminal",
                    })
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .margin(vec2(10.0, 8.0)),
            );
            if f.focus {
                r.request_focus();
                f.focus = false;
            }
            let submit = r.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
            // images: ⌘V, drop, 📷 Screenshot (copied into the new copy when it starts)
            if let Some(e) = attach::strip(ui, &mut f.prompt, None, true) {
                self.notes.push((e, false, None));
            }
            ui.add_space(6.0);
            if f.mode == StartMode::Chat {
                ui.checkbox(&mut f.run_commands, "Let it run commands (tests, builds, installs)");
            }
            if f.mode == StartMode::Chat && f.run_commands {
                let (how, warn) = clis::run_note(f.kind);
                ui.label(RichText::new(how).small().color(if warn { p.yellow } else { p.subtext }));
            }
            if total == 1 {
                ui.checkbox(&mut f.auto_pr, "Open a draft pull request when it's done")
                    .on_hover_text("Like GitHub's coding agent: commit, push and open a draft PR once it finishes with changes");
            }
            // workspace setup of this repository
            ui.horizontal_wrapped(|ui| {
                let mut parts = Vec::new();
                if !cfg.copy.is_empty() {
                    parts.push(format!("copies {}", cfg.copy.join(", ")));
                }
                if !cfg.setup.trim().is_empty() {
                    parts.push(format!("runs `{}`", cfg.setup));
                }
                let text = if parts.is_empty() {
                    "Workspace: nothing to set up".to_string()
                } else {
                    format!("Workspace: {}", parts.join(" · "))
                };
                ui.label(RichText::new(text).small().color(p.subtext));
                if ui.link(RichText::new("edit").small()).clicked() {
                    edit_ws = true;
                }
            });
            ui.checkbox(&mut f.here, "Right here — in the project's folder, on its current branch")
                .on_hover_text(
                    "No copy and no new branch: the agent edits your folder directly, like running it in a terminal. Merge, Update from base and Restore don't apply; commit from Git → Changes.",
                );
            ui.label(
                RichText::new(if f.here {
                    "It works right in your folder — its edits are your working copy, next to yours. \
                     One agent at a time here; commit from Git → Changes when you're happy."
                } else {
                    "It works in its own copy of the repository (a git worktree on a new agent/… branch) — \
                     your folder isn't touched. You can keep chatting with it, then review and merge."
                })
                .small()
                .color(p.faint),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                // an empty prompt opens an empty chat (or the terminal) — several runs need a task
                let ok = exe.is_some() && (total == 1 || !f.prompt.trim().is_empty());
                let label = match f.mode {
                    StartMode::Chat if f.prompt.trim().is_empty() => {
                        format!("▶  Open chat  ({})", theme::shortcut("Enter"))
                    }
                    StartMode::Chat => format!("▶  Start  ({})", theme::shortcut("Enter")),
                    StartMode::Terminal => format!("▶  Open in terminal  ({})", theme::shortcut("Enter")),
                };
                if theme::primary_button(ui, &label, ok).clicked()
                    || (submit && ok)
                {
                    start = true;
                }
                if ui
                    .add_enabled(!f.prompt.trim().is_empty(), egui::Button::new("Save for later").min_size(vec2(0.0, 28.0)))
                    .on_hover_text("Put it in the board's To do column and start it when you're ready")
                    .clicked()
                {
                    save = true;
                }
                if ui.add(egui::Button::new("Cancel").min_size(vec2(0.0, 28.0))).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            });
        });
        if edit_ws {
            let repo = f.repo.clone();
            self.open_workspace_dialog(&repo);
        }
        if let Some((kind, profile)) = sign_in {
            if let Err(e) = self.open_signin(kind, None, profile.as_deref(), ctx) {
                self.notes.push((e, false, None));
            }
        }
        if start {
            self.start_new();
        } else if save {
            if let Some(f) = self.new_task.take() {
                let id = self.next_id;
                self.next_id += 1;
                self.drafts.push(Draft {
                    id,
                    repo: f.repo,
                    repo_name: f.repo_name,
                    base: f.base,
                    prompt: f.prompt,
                    kind: f.kind,
                    also: f.also,
                    copies: f.copies,
                    mode: f.mode,
                    model: f.model,
                    plan: f.plan,
                    profile: f.profile,
                    auto_pr: f.auto_pr,
                });
                self.show_board = true;
            }
        } else if close {
            self.new_task = None;
        }
    }

    /// Start a saved task (To do column).
    pub fn start_draft(&mut self, id: u64) {
        if self.drafts.iter().any(|d| d.id == id) {
            self.edit_draft(id);
            self.start_new();
        }
    }

    /// Open a saved task in New chat (it leaves the To do column).
    pub fn edit_draft(&mut self, id: u64) {
        let Some(i) = self.drafts.iter().position(|d| d.id == id) else {
            return;
        };
        let d = self.drafts.remove(i);
        let installed: Vec<_> = AgentKind::all().iter().map(|k| (*k, k.find())).collect();
        self.new_task = Some(NewTask {
            here: false,
            repo: d.repo,
            repo_name: d.repo_name,
            base: d.base,
            prompt: d.prompt,
            kind: d.kind,
            also: d.also,
            copies: d.copies.max(1),
            mode: d.mode,
            run_commands: true,
            model: d.model,
            plan: d.plan,
            profile: d.profile,
            auto_pr: d.auto_pr,
            installed,
            focus: true,
            target: None,
        });
    }

    fn restore_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, k)) = self.restore_ask else {
            return;
        };
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            self.restore_ask = None;
            return;
        };
        let Some(cp) = t.x.checkpoints.get(k).cloned() else {
            self.restore_ask = None;
            return;
        };
        let msg = t
            .log
            .get(cp.log_len)
            .map(|l| first_line(&l.text, 80))
            .unwrap_or_default();
        let mut go = None;
        egui::Modal::new(egui::Id::unique("agent_restore")).show(ctx, |ui| {
            ui.set_width(460.0);
            let p = pal(ui);
            ui.label(RichText::new("↶ Restore the agent's files?").size(17.0).strong().color(p.text_strong));
            ui.add_space(6.0);
            ui.label(format!("The agent's copy goes back to how it was just before “{msg}”."));
            ui.label(
                RichText::new("Everything it changed after that is undone (commits too). The state right now is saved first, so you can undo this.")
                    .color(p.subtext),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new("Restore").strong().color(p.on_accent)).fill(p.red).stroke(egui::Stroke::NONE))
                    .clicked()
                {
                    go = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    go = Some(false);
                }
            });
        });
        match go {
            Some(true) => {
                self.restore_ask = None;
                match checkpoint::take(
                    &t.worktree,
                    &t.ref_base(),
                    t.x.checkpoints.len() + 1000,
                    t.log.len(),
                ) {
                    Ok(undo) => t.x.undo = Some(undo),
                    Err(e) => t.push(
                        Role::Info,
                        format!("(couldn't save the current state: {e})"),
                    ),
                }
                self.pending.push(TaskAction::Restore {
                    task: t.id,
                    repo: t.repo.clone(),
                    worktree: t.worktree.clone(),
                    head: cp.head,
                    snapshot: cp.snapshot,
                    note: format!("The files were put back to how they were before “{msg}”."),
                });
            }
            Some(false) => self.restore_ask = None,
            None => {}
        }
    }

    fn workspace_dialog(&mut self, ctx: &egui::Context) {
        let Some((repo, cfg)) = &mut self.ws_dialog else {
            return;
        };
        let mut done: Option<bool> = None;
        let mut detect = false;
        egui::Modal::new(egui::Id::unique("agent_workspace")).show(ctx, |ui| {
            ui.set_width(560.0);
            let p = pal(ui);
            ui.label(RichText::new("Workspace setup").size(17.0).strong().color(p.text_strong));
            ui.label(
                RichText::new(format!(
                    "For every agent copy of {} — like Conductor's setup / run scripts. Each chat gets its own port in $FOXGIT_PORT; $FOXGIT_ROOT_PATH is this repository.",
                    repo.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                ))
                .small()
                .color(p.subtext),
            );
            ui.add_space(8.0);
            egui::Grid::new("ws_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Copy files");
                let mut text = cfg.copy.join("\n");
                if ui
                    .add(egui::TextEdit::multiline(&mut text).hint_text(".env\n.env.local").desired_rows(3).desired_width(380.0))
                    .on_hover_text("Files that aren't in git but the app needs (one per line)")
                    .changed()
                {
                    cfg.copy = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                }
                ui.end_row();
                ui.label("Setup");
                ui.add(egui::TextEdit::singleline(&mut cfg.setup).hint_text("pnpm install").desired_width(380.0))
                    .on_hover_text("Runs once in each new copy, before the agent starts");
                ui.end_row();
                ui.label("Run app");
                ui.add(egui::TextEdit::singleline(&mut cfg.run).hint_text("pnpm run dev -- --port $FOXGIT_PORT").desired_width(380.0))
                    .on_hover_text("Terminal tab → ▶ Run app");
                ui.end_row();
                ui.label("Tests");
                ui.add(egui::TextEdit::singleline(&mut cfg.test).hint_text("pnpm test").desired_width(380.0))
                    .on_hover_text("Run tests, and Auto-test after every turn");
                ui.end_row();
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Save", true).clicked() {
                    done = Some(true);
                }
                if ui.button("Detect again").clicked() {
                    detect = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = Some(false);
                }
            });
        });
        if detect {
            *cfg = workspace::detect(repo);
        }
        match done {
            Some(true) => {
                if let Some((repo, cfg)) = self.ws_dialog.take() {
                    self.set_repo_cfg(&repo, cfg);
                }
            }
            Some(false) => self.ws_dialog = None,
            None => {}
        }
    }

    /// Start the chat set up in the New chat dialog.
    pub fn start_new(&mut self) {
        let Some(f) = self.new_task.take() else {
            return;
        };
        self.last_kind = f.kind;
        self.last_mode = f.mode;
        if f.also.is_empty() {
            self.last_models.retain(|(k, _)| *k != f.kind);
            self.last_models.push((f.kind, f.model.clone()));
        }
        // right here: one chat in the folder (several can't share it)
        let (also, copies) = if f.here {
            (Vec::new(), 1)
        } else {
            (f.also.clone(), f.copies)
        };
        let kinds: Vec<AgentKind> = std::iter::once(f.kind).chain(also).collect();
        let total = kinds.len() * copies;
        let mut group = None;
        let mut first = None;
        for (ki, kind) in kinds.iter().enumerate() {
            let Some(exe) = f
                .installed
                .iter()
                .find(|(k, _)| k == kind)
                .and_then(|(_, p)| p.clone())
            else {
                continue;
            };
            for c in 0..copies {
                let one = NewTask {
                    here: f.here,
                    repo: f.repo.clone(),
                    repo_name: f.repo_name.clone(),
                    base: f.base.clone(),
                    prompt: f.prompt.clone(),
                    kind: *kind,
                    also: Vec::new(),
                    copies: 1,
                    mode: f.mode,
                    run_commands: f.run_commands,
                    model: if ki == 0 {
                        f.model.clone()
                    } else {
                        String::new()
                    },
                    plan: f.plan,
                    profile: if ki == 0 { f.profile.clone() } else { None },
                    auto_pr: f.auto_pr && total == 1,
                    installed: Vec::new(),
                    focus: false,
                    target: f.target.clone(),
                };
                let id = self.create(one, exe.clone());
                if total > 1 {
                    let g = *group.get_or_insert(id);
                    if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                        t.group = Some(g);
                        let n = if f.copies > 1 {
                            format!(" #{}", c + 1)
                        } else {
                            String::new()
                        };
                        t.title = format!("{} · {}{n}", t.title, kind.name());
                    }
                }
                first.get_or_insert(id);
            }
        }
        if let Some(id) = first {
            self.opened = self
                .tasks
                .iter()
                .find(|t| t.id == id)
                .map(|t| (t.repo.clone(), id));
            if total > 1 {
                // several runs: show them side by side on the board
                self.show_board = true;
            }
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,chatpics`): the open chat made a page and an image (written into
    /// its copy) — their pictures under the step, Rendered in the Files tab.
    #[cfg(debug_assertions)]
    pub fn demo_pictures(&mut self, id: u64, view: bool) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let wt = t.worktree.clone();
        let _ = std::fs::create_dir_all(wt.join("site"));
        let _ = std::fs::write(
            wt.join("site/checkout.html"),
            "<!doctype html><meta charset=utf-8><style>body{font-family:-apple-system;background:#f6f8f6;margin:40px}h1{color:#1f6b4f}.card{background:#fff;border-radius:14px;padding:22px;box-shadow:0 4px 14px #0002;width:460px}button{background:#1f6b4f;color:#fff;border:0;border-radius:9px;padding:11px 18px;font-size:15px}</style><h1>ชำระเงิน · Checkout</h1><div class=card><p>3 items · ฿1,250</p><button>Pay now</button></div>",
        );
        let _ = std::fs::write(
            wt.join("site/logo.png"),
            include_bytes!("../assets/icon/foxlayers-256.png"),
        );
        t.push(Role::You, "Make a checkout page with our logo".into());
        t.push(Role::Tool, "Write site/checkout.html".into());
        t.push(Role::Tool, "Write site/logo.png".into());
        t.push(
            Role::Agent,
            "Done — `site/checkout.html` with the cart card and the logo next to it.".into(),
        );
        // mock-ups made with a command (not an edit), named in the answer
        let dir = wt.join(".foxgit/mockups/lotto-bet");
        let _ = std::fs::create_dir_all(&dir);
        let _ = demo_mockup(1280, 800, 4).save(dir.join("desktop.png"));
        let _ = demo_mockup(390, 844, 1).save(dir.join("mobile.png"));
        let _ = std::fs::write(
            dir.join("index.html"),
            "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><link rel=stylesheet href=style.css><header>แทงหวย · Lotto</header><main><div class=card><h2>3 ตัวบน</h2><input placeholder=\"เลข 3 หลัก\"><button>แทงเลย</button></div><div class=card><h2>2 ตัวล่าง</h2><input placeholder=\"เลข 2 หลัก\"><button>แทงเลย</button></div></main>",
        );
        let _ = std::fs::write(
            dir.join("style.css"),
            "body{margin:0;font-family:-apple-system,system-ui;background:#f6f6f8}header{background:#d23a3a;color:#fff;padding:16px 24px;font-size:20px;font-weight:600}main{display:grid;grid-template-columns:repeat(auto-fill,minmax(240px,1fr));gap:16px;padding:24px}.card{background:#fff;border-radius:14px;padding:18px;box-shadow:0 3px 12px #0001}input{width:100%;box-sizing:border-box;padding:10px;border:1px solid #ddd;border-radius:8px;margin:8px 0}button{background:#d23a3a;color:#fff;border:0;border-radius:8px;padding:10px 16px;font-size:15px}",
        );
        t.push(Role::You, "ทำ mockup หน้าแทงหวยให้ดูหน่อย".into());
        t.push(
            Role::Tool,
            "Write .foxgit/mockups/lotto-bet/index.html".into(),
        );
        t.push(
            Role::Tool,
            "Bash: npx playwright screenshot .foxgit/mockups/lotto-bet/index.html".into(),
        );
        t.push(
            Role::Agent,
            "ผมทำ mockup หน้าแทงหวยไว้ 2 ภาพ ยังไม่ได้แก้โค้ดจริง รอคุณดูและเลือกก่อน\n\n- **Desktop:** `.foxgit/mockups/lotto-bet/desktop.png`\n- **Mobile:** `.foxgit/mockups/lotto-bet/mobile.png`\n- ต้นฉบับ HTML อยู่ที่ `.foxgit/mockups/lotto-bet/index.html` เปิดดูในเบราว์เซอร์ได้".into(),
        );
        if view {
            t.x.wb.viewer = Some(crate::preview::Viewer {
                files: ["desktop.png", "mobile.png"]
                    .iter()
                    .map(|n| (format!(".foxgit/mockups/lotto-bet/{n}"), dir.join(n)))
                    .collect(),
                at: 0,
            });
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,chatlong[:big]`): a long brief sent (folded) and another one
    /// in the open chat's message box (`big` = the big box).
    #[cfg(debug_assertions)]
    pub fn demo_long(&mut self, id: u64, big: bool) {
        let brief = |n: usize| {
            let mut s = String::from("Rework the checkout flow — the brief:\n");
            for k in 1..=n {
                s.push_str(&format!(
                    "{k}. Step {k}: keep the cart total in sync with the server and show ฿ prices with two decimals\n"
                ));
            }
            s.push_str("Run the tests before you finish.");
            s
        };
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.push(Role::You, brief(30));
            t.push(Role::Agent, "On it — starting with the cart total.".into());
            t.input = brief(40);
            t.x.wb.big_input = big;
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,chathost[:btw|limit]`, after `agentsfake:chat`): what Claude
    /// Code asks from the chat — a permission and a question —, the context meter at 62 % with
    /// effort high; `btw` = the side chat with a question answered and a suggested next message;
    /// `limit` = paused on a usage limit. Nothing runs.
    #[cfg(debug_assertions)]
    pub fn demo_host(&mut self, id: u64, arg: &str) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        t.x.context = (124_000, 200_000);
        t.x.effort = "high".into();
        match arg {
            "btw" => {
                t.input.clear();
                t.x.wb.attached.clear();
                t.x.btw.open = true;
                t.x.btw.items.push(btw::Item {
                    q: "why did you pick a token bucket over a fixed window?".into(),
                    a: "A token bucket lets short bursts through (up to `RATE`) and still holds the average, so a page that fires 5 requests at once isn't punished. A fixed window would reset at the minute boundary and allow 2× the rate across it.".into(),
                    state: btw::State::Done,
                });
                t.x.suggest.text = Some((
                    t.log.len(),
                    "Add a test for the burst at the window edge".into(),
                ));
            }
            "limit" => {
                t.x.resume_at = Some((
                    chrono::Utc::now().timestamp() + 2 * 3600 + 11 * 60,
                    "The usage limit has lifted — carry on where you left off.".into(),
                ));
            }
            _ => {
                let parse = |j: &str| host::parse_ask(&serde_json::from_str(j).unwrap());
                t.x.asks.extend(parse(r#"{"type":"control_request","request_id":"d1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"npm install express-rate-limit@7"},"description":"Install the rate-limit middleware","permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm install:*"}],"behavior":"allow","destination":"localSettings"}]}}"#));
                t.x.asks.extend(parse(r#"{"type":"control_request","request_id":"d2","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Where should the limit apply?","header":"Scope","options":[{"label":"Public API only","description":"/api/public/*"},{"label":"Every route","description":"Including admin"},{"label":"Per API key","description":"Separate buckets per key"}],"multiSelect":false}]},"requires_user_interaction":true}}"#));
            }
        }
    }

    /// Dev only (`FOXGIT_DEMO=newchat:here`): New chat with "Right here" ticked.
    #[cfg(debug_assertions)]
    pub fn demo_here(&mut self) {
        if let Some(f) = &mut self.new_task {
            f.here = true;
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,chatmd`): an answer with a Thai table, inline code and a list
    /// whose items go on over several lines — for checking how answers render.
    #[cfg(debug_assertions)]
    pub fn demo_markdown(&mut self, id: u64) {
        let text = "ผมไล่จากเอกสารแผนใน `docs/` แล้วเทียบกับโค้ดบน `main` ทีละข้อ\n\n\
## 1. ทำได้เลย (backend มีครบแล้ว)\n\n\
| เรื่อง | สถานะ |\n|---|---|\n\
| คอลัมน์ close และ close rate ในรายงานดีลขายตรง (FE-12) | `GET /boapi/report/daily` ส่ง `closes` กับ `impressedCloses` มาแล้ว แต่ `ReportTab.vue` ยังไม่แสดง |\n\
| แปลภาษา Pages Studio | หน้าแก้ไขเพจและ `packages/page-kit` ยังเป็นภาษาไทยอย่างเดียว ส่วนอื่นของเว็บแปลครบ 27 ภาษาแล้ว |\n\
| **Round flag** | on the `codex/pages-builder-ui` branch — [PR #41](https://github.com/o/r/pull/41) |\n\n\
## 2. รอ backend ตอบก่อน\n\n\
1. **ลืมรหัสผ่าน** — ยังไม่มีเส้นสำหรับรีเซ็ต\n   ต้องให้ backend เพิ่ม `POST /auth/reset` ก่อน\n\
2. **ผูกบัญชี Google ของ superadmin**: ต้องให้ backend ตอบเส้นนี้เป็น JSON ก่อน\n\
- รายงานแยกตามรูปแบบโฆษณา (`group_by=format`): ยังไม่อยู่ใน Apidog\n";
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.log.push(Line::new(Role::Agent, text.to_string()));
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,agentsfake,signin[:window]`): the open chat's message failed —
    /// Claude Code isn't signed in — with a made-up profile "work" signed in elsewhere; `window`
    /// = the Sign in window too (a stand-in command, nothing signs in). No CLI runs.
    #[cfg(debug_assertions)]
    pub fn demo_signin(&mut self, id: u64, arg: &str) {
        let ctx = self.ctx.clone();
        let kind = AgentKind::Claude;
        let dir = std::env::temp_dir().join("foxgit-demo-claude-work");
        if !self.profiles.iter().any(|p| p.name == "work") {
            let mut v = self.profiles.clone();
            v.push(Profile {
                name: "work".into(),
                kind,
                dir: dir.clone(),
                default: false,
            });
            self.set_profiles(v);
        }
        signin::learn(
            kind,
            &signin::envs_for(kind, &dir.display().to_string()),
            signin::State::In("ann@example.com · Team".into()),
        );
        signin::learn(kind, &[], signin::State::Out);
        let msg = "ทำ livechat แบบ askmepagev2 เสร็จหรือยัง";
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.kind = kind;
            t.runner = None;
            t.push(Role::You, msg.into());
            t.push(
                Role::Info,
                "Copied .env into the agent's copy. Setup `yarn install` done in 64 s.".into(),
            );
            t.push_meta(
                Role::Error,
                "Not logged in · Please run /login".into(),
                workbench::model::Meta::SignIn,
            );
            let stats = workbench::model::TurnStats {
                outcome: workbench::model::Outcome::Failed,
                files: 0,
                secs: 67,
                cost: 0.0,
                tests: None,
            };
            t.push_meta(
                Role::Info,
                stats.text(),
                workbench::model::Meta::Turn(stats),
            );
            t.status = Status::Failed;
            t.x.signin_card = true;
            t.x.signin_retry = Some(msg.into());
        }
        if arg == "window" {
            self.signin = Some(signin::Flow::demo(
                kind,
                signin::place_of(kind, None),
                Some(id),
                &ctx,
            ));
        }
    }

    /// Dev only (`FOXGIT_DEMO=…,chatinput:<text>`): text typed in the open chat's message box,
    /// focused with the cursor at its end.
    #[cfg(debug_assertions)]
    pub fn demo_input(&mut self, id: u64, text: &str) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.input = text.to_string();
            t.x.wb.focus_input = true;
        }
    }

    /// Dev only (`FOXGIT_DEMO=agentsfake[:chat|changes|terminal]`): made-up chats with real
    /// worktrees and edits, for layout checks without running an AI.
    #[cfg(debug_assertions)]
    pub fn demo_fill(&mut self, repo: &Path, name: &str, base: &str, pane: &str) -> Option<u64> {
        let mk = |agents: &mut Agents,
                  kind: AgentKind,
                  title: &str,
                  edits: &[(&str, &str)],
                  log: &[(Role, &str)],
                  status: Status,
                  cost: f64| {
            let id = agents.next_id;
            agents.next_id += 1;
            let slug = slug(title, id);
            let wt = agents
                .worktree_root
                .join(format!("{}-demo", sanitize(name)))
                .join(&slug);
            let branch = format!("agent/{slug}");
            let _ = create_worktree(repo, &wt, &branch, base);
            for (f, text) in edits {
                let path = wt.join(f);
                if let Some(d) = path.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(path, text);
            }
            let mut t = Task {
                id,
                kind,
                title: title.into(),
                repo: repo.to_path_buf(),
                worktree: wt,
                branch,
                base: base.into(),
                run_commands: true,
                status,
                session: None,
                log: log
                    .iter()
                    .map(|(r, x)| Line::new(*r, x.to_string()))
                    .collect(),
                cost,
                changes: (0, 0),
                worktree_ready: true,
                queue: VecDeque::new(),
                input: String::new(),
                started: None,
                runner: None,
                pane: Pane::Chat,
                run: crate::runner::RunPanel::embedded(Vec::new()),
                model: if kind == AgentKind::Claude {
                    "sonnet".into()
                } else {
                    String::new()
                },
                plan: false,
                profile: None,
                envs: Vec::new(),
                group: None,
                review: Default::default(),
                renaming: None,
                mode: StartMode::Chat,
                launch: None,
                creating: None,
                x: Extra::default(),
            };
            t.refresh_changes();
            agents.tasks.push(t);
            id
        };
        let main_rs = "fn main() {\n    let limit = std::env::var(\"RATE\").unwrap_or(\"100\".into());\n    println!(\"shop, rate limit {limit}/min\");\n}\n// health check\n// rate limiting\n";
        let log = [
            (
                Role::You,
                "Add a configurable rate limit to the public endpoints",
            ),
            (Role::Tool, "Read src/main.rs"),
            (Role::Tool, "Edit src/main.rs"),
            (Role::Tool, "Run cargo test"),
            (
                Role::Agent,
                "Done — the limit comes from RATE (default 100/min). Tests pass.",
            ),
        ];
        let mut ids = Vec::new();
        for (k, c) in [
            (AgentKind::Claude, 0.42),
            (AgentKind::Codex, 0.0),
            (AgentKind::Hermes, 0.18),
        ] {
            let id = mk(
                self,
                k,
                &format!("Add a configurable rate limit · {}", k.name()),
                &[
                    ("src/main.rs", main_rs),
                    ("src/limit.rs", "pub const DEFAULT: u32 = 100;\n"),
                ],
                &log,
                if k == AgentKind::Codex {
                    Status::Failed
                } else {
                    Status::Idle
                },
                c,
            );
            ids.push(id);
        }
        let g = ids[0];
        for t in self.tasks.iter_mut().filter(|t| ids.contains(&t.id)) {
            t.group = Some(g);
        }
        let single = mk(
            self,
            AgentKind::Claude,
            "Write tests for the orders API",
            &[("src/orders.rs", "pub fn list() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn lists() {\n        super::list();\n    }\n}\n")],
            &[
                (Role::You, "Write tests for the orders API"),
                (Role::Tool, "Read src/orders.rs"),
                (Role::Agent, "I added a test module to src/orders.rs. Want me to cover pagination too?"),
            ],
            Status::Idle,
            0.07,
        );
        let waiting = mk(
            self,
            AgentKind::Hermes,
            "Why is checkout slow on mobile?",
            &[],
            &[
                (Role::You, "Why is checkout slow on mobile?"),
                (Role::Agent, "Two things stand out:\n\n1. Images load at full size\n2. The cart re-renders on every keystroke\n\nWant me to fix both?"),
            ],
            Status::Idle,
            0.02,
        );
        if pane == "plan" {
            if let Some(w) = self.tasks.iter_mut().find(|t| t.id == waiting) {
                w.plan = true;
            }
            return Some(waiting);
        }
        let did = self.next_id;
        self.next_id += 1;
        self.drafts.push(Draft {
            id: did,
            repo: repo.to_path_buf(),
            repo_name: name.into(),
            base: base.into(),
            prompt: "Add rate limiting tests for the public API".into(),
            kind: AgentKind::Claude,
            also: vec![AgentKind::Hermes],
            copies: 1,
            mode: StartMode::Chat,
            model: String::new(),
            plan: false,
            profile: None,
            auto_pr: true,
        });
        let t = self.tasks.iter_mut().find(|t| t.id == single)?;
        t.x.review_text = "1. `src/orders.rs:7` — the test only calls `list()`; it never checks the result. Assert on what it returns.\n2. `src/orders.rs:1` — `list()` returns nothing; tests can't catch a regression. Return the orders.".into();
        t.x.review_kind = Some(AgentKind::Hermes);
        t.x.test_cmd = "cargo test".into();
        t.x.auto_test = true;
        t.x.auto_pr = true;
        match pane {
            "changes" => t.pane = Pane::Changes,
            "files" => t.pane = Pane::Files,
            "terminal" => t.pane = Pane::Terminal,
            "chat" => {
                t.input = "Also cover pagination".into();
                t.x.wb.attached = vec!["src/orders.rs".into()];
            }
            "steps" => {
                steps::demo(t);
                workbench::demo::tab(&self.ctx, workbench::Tab::Steps);
            }
            "split" | "split3" | "workbench" | "review" => {
                return workbench::demo::fill(self, single, pane);
            }
            _ => return None,
        }
        Some(single)
    }

    /// Dev only (`FOXGIT_DEMO=newchat:terminal`): the New chat dialog in a given mode.
    #[cfg(debug_assertions)]
    pub fn demo_mode(&mut self, terminal: bool) {
        self.last_mode = if terminal {
            StartMode::Terminal
        } else {
            StartMode::Chat
        };
    }

    fn create(&mut self, mut f: NewTask, exe: PathBuf) -> u64 {
        // no profile picked: the agent's default one (kept by the chat — its sessions live in
        // that profile's folder)
        if f.profile.is_none() {
            f.profile = self.default_profile(f.kind).map(|p| p.name.clone());
        }
        let id = self.next_id;
        self.next_id += 1;
        let slug = slug(&f.prompt, id);
        let repo_key = format!(
            "{}-{:06x}",
            sanitize(&f.repo_name),
            path_hash(&f.repo) & 0xff_ffff
        );
        // right here: the project's own folder, on its current branch (no copy)
        let here = f.here.then(|| head_of(&f.repo));
        let worktree = match &here {
            Some(_) => f.repo.clone(),
            None => self.worktree_root.join(repo_key).join(&slug),
        };
        let terminal_mode = f.mode == StartMode::Terminal;
        // Chat with no first message: an empty chat, waiting for you
        let empty_chat = !terminal_mode && f.prompt.trim().is_empty();
        let title = match first_line(&f.prompt, 60) {
            t if t.is_empty() && terminal_mode => format!("{} in the terminal", f.kind.name()),
            t if t.is_empty() => NEW_CHAT.to_string(),
            t => t,
        };
        let mut envs = profile_env(&self.profiles, f.profile.as_deref(), f.kind);
        envs.extend(workspace::env(&f.repo, &worktree, id));
        let cfg = self.repo_cfg(&f.repo);
        let setup = (here.is_none() && (!cfg.copy.is_empty() || !cfg.setup.trim().is_empty()))
            .then(|| workspace::Setup {
                root: f.repo.clone(),
                copy: cfg.copy.clone(),
                cmd: cfg.setup.clone(),
            });
        let hint = self.take_hint(&f.repo, &f.prompt);
        let links = hint.as_ref().map(|h| h.links.clone()).unwrap_or_default();
        let branch = match &here {
            Some((head, _)) => head.clone(),
            None => hint
                .and_then(|h| remote::hint_branch_name(&f.repo, &h.branch))
                .unwrap_or_else(|| format!("agent/{slug}")),
        };
        let base = match &here {
            Some((head, _)) => head.clone(),
            None => f.base,
        };
        let mut task = Task {
            id,
            kind: f.kind,
            title,
            repo: f.repo,
            worktree,
            branch,
            base,
            run_commands: f.run_commands,
            status: Status::Running,
            session: None,
            log: Vec::new(),
            cost: 0.0,
            changes: (0, 0),
            worktree_ready: here.is_some(),
            queue: VecDeque::new(),
            input: String::new(),
            started: None,
            runner: None,
            pane: Pane::Chat,
            run: crate::runner::RunPanel::embedded(envs.clone()),
            model: f.model.clone(),
            plan: f.plan,
            profile: f.profile.clone(),
            envs,
            group: None,
            review: Default::default(),
            renaming: None,
            mode: f.mode,
            launch: None,
            creating: None,
            x: Extra {
                exe: Some(exe.clone()),
                auto_pr: f.auto_pr,
                push_to: f.target.clone(),
                test_cmd: cfg.test.clone(),
                run_cmd: cfg.run.clone(),
                setup,
                links,
                here: here.is_some(),
                here_start: here.as_ref().and_then(|h| h.1.clone()),
                ..Default::default()
            },
        };
        if here.is_some() {
            task.push(
                Role::Info,
                format!(
                    "Working right in your folder on {} — no copy: {}'s edits are your working copy. Commit them from Git → Changes when you're happy.",
                    task.branch,
                    f.kind.name()
                ),
            );
        }
        if terminal_mode || empty_chat {
            // make its copy of the repository now; then run the agent's own interface in it
            // (Terminal), or wait for the first message (empty chat)
            task.status = Status::Idle;
            if terminal_mode {
                task.pane = Pane::Terminal;
                task.launch = Some(f.prompt.clone());
                task.push(
                    Role::Info,
                    format!(
                        "Started {} in the Terminal tab. Chat messages here run it headless in the same copy of the repository.",
                        f.kind.name()
                    ),
                );
            } else if here.is_none() {
                task.push(
                    Role::Info,
                    format!(
                        "Ready — type your first message below. {} works in its own copy of the repository (branch {}); the Files and Terminal tabs open it.",
                        f.kind.name(),
                        task.branch
                    ),
                );
            }
        }
        if (terminal_mode || empty_chat) && here.is_none() {
            let (tx, rx) = channel();
            let (repo, wt, branch, base, ctx) = (
                task.repo.clone(),
                task.worktree.clone(),
                task.branch.clone(),
                task.base.clone(),
                self.ctx.clone(),
            );
            let (setup, envs) = (task.x.setup.take(), task.envs.clone());
            std::thread::spawn(move || {
                // start from the base as it is on the remote now
                let (base, _) = refresh_base(&repo, &base);
                let r = create_worktree(&repo, &wt, &branch, &base).map(|_| {
                    if let Some(s) = setup {
                        let _ = s.apply(&wt, &envs);
                    }
                });
                let _ = tx.send(r);
                ctx.request_repaint();
            });
            task.creating = Some(rx);
        } else if !(terminal_mode || empty_chat) {
            task.send(f.prompt.trim().to_string(), exe, &self.ctx);
        }
        self.tasks.push(task);
        id
    }

    // ------------------------------------------------------------------ background results

    /// Read what the agents printed. Returns toasts (text, ok, the chat it's about).
    pub fn poll(&mut self) -> Vec<(String, bool, Option<u64>)> {
        automations::tick(self);
        let ctx = self.ctx.clone();
        // `/login` typed in a chat (or Sign in on its card)
        let wants: Vec<(u64, AgentKind)> = self
            .tasks
            .iter_mut()
            .filter_map(|t| std::mem::take(&mut t.x.signin_request).then_some((t.id, t.kind)))
            .collect();
        for (id, kind) in wants {
            if let Err(e) = self.open_signin(kind, Some(id), None, &ctx) {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    t.push(Role::Error, e);
                }
            }
        }
        for t in &mut self.tasks {
            if let Some(rx) = &t.creating {
                if let Ok(r) = rx.try_recv() {
                    t.creating = None;
                    match r {
                        Ok(()) => {
                            t.worktree_ready = true;
                            t.refresh_changes();
                            // a message typed in an empty chat while its copy was being made
                            if t.mode == StartMode::Chat && t.runner.is_none() {
                                if let (Some(next), Some(exe)) = (t.queue.pop_front(), t.exe()) {
                                    t.send(next, exe, &ctx);
                                }
                            }
                        }
                        Err(e) => {
                            t.launch = None;
                            t.status = Status::Failed;
                            t.push(Role::Error, e);
                        }
                    }
                }
            }
            t.poll_review();
            t.poll_btw();
            t.x.suggest.poll();
            // a usage limit lifted: carry on by itself
            if let Some((at, _)) = &t.x.resume_at {
                if t.runner.is_none()
                    && t.creating.is_none()
                    && chrono::Utc::now().timestamp() >= *at
                {
                    if let Some((_, msg)) = t.x.resume_at.take() {
                        t.x.steps.resume_after_retry();
                        t.say_via(
                            msg,
                            "sent by itself when the usage limit lifted".into(),
                            &ctx,
                        );
                    }
                }
            }
            // Auto-test: the tests ran after the agent's turn
            if let Some(rx) = &t.x.testing {
                if let Ok(r) = rx.try_recv() {
                    t.x.testing = None;
                    match r {
                        Ok(out) => {
                            t.turn_tested(true, &out);
                            t.push(Role::Info, format!("✔ Tests pass (`{}`)", t.x.test_cmd));
                            t.x.auto_tries = 0;
                            tasklinks::finished(t, &mut self.link_events);
                            if let Some(a) = t.finish_action() {
                                self.pending.push(a);
                            }
                        }
                        Err(out) if t.x.auto_tries < 3 => {
                            t.turn_tested(false, &out);
                            t.x.auto_tries += 1;
                            t.push(
                                Role::Info,
                                format!(
                                    "✗ Tests failed — sending the output back (try {} of 3)",
                                    t.x.auto_tries
                                ),
                            );
                            let msg = format!(
                                "The tests failed (`{}`):\n```\n{out}\n```\nFix the code so they pass. Don't weaken, skip or delete tests.",
                                t.x.test_cmd
                            );
                            let via = format!(
                                "auto-test · try {} of 3 · sent automatically",
                                t.x.auto_tries
                            );
                            t.say_via(msg, via, &ctx);
                        }
                        Err(out) => {
                            t.turn_tested(false, &out);
                            t.push(
                                Role::Error,
                                "Tests still fail after 3 tries — over to you.".into(),
                            );
                            t.x.auto_tries = 0;
                            self.notes.push((
                                format!("“{}”: tests still fail", t.title),
                                false,
                                Some(t.id),
                            ));
                        }
                    }
                }
            }
            // asked to stop and still going: end it the hard way
            if t.x
                .stop_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(5))
            {
                t.x.stop_at = None;
                if let Some(r) = &t.runner {
                    if let Ok(mut c) = r.child.lock() {
                        if let Some(child) = c.as_mut() {
                            let _ = child.kill();
                        }
                    }
                }
            }
            // only its background tasks keep it going, for long: no more new messages (Claude
            // Code then stops them and ends the run, as it did before)
            if let Some(r) = &mut t.runner {
                if r.idle_since.is_some_and(|at| at.elapsed() > BG_IDLE) {
                    r.idle_since = None;
                    r.with_io(|io| io.result());
                }
            }
            let msgs: Vec<Msg> = match &t.runner {
                Some(r) => r.rx.try_iter().collect(),
                None => continue,
            };
            let mut finished = None;
            for m in msgs {
                match m {
                    Msg::Ev(ev) => {
                        if let Some(r) = &mut t.runner {
                            match ev {
                                Ev::Result { .. } => {
                                    r.got_result = true;
                                    r.idle_since = Some(Instant::now());
                                }
                                // a message sent while it waited on background tasks: a new
                                // turn in this run (it works again, not "waiting on …")
                                Ev::Taken if r.idle_since.is_some() => {
                                    r.got_result = false;
                                    r.idle_since = None;
                                }
                                _ => {}
                            }
                        }
                        t.apply(ev);
                    }
                    Msg::Checkpoint(cp) => t.x.checkpoints.push(cp),
                    Msg::Unread(left) => {
                        t.push(
                            Role::Info,
                            format!(
                                "It finished before reading {} you sent meanwhile — {} next.",
                                workbench::model::plural(left.len(), "message"),
                                if left.len() == 1 {
                                    "it goes"
                                } else {
                                    "they go"
                                }
                            ),
                        );
                        t.queue.extend(left);
                    }
                    // CLIs print their session id on stderr; that's not chat material
                    Msg::Stderr(line) if line.to_lowercase().starts_with("session") => {}
                    Msg::Stderr(line) => t.push(Role::Info, line),
                    Msg::Failed(e) => {
                        t.push(Role::Error, e);
                        finished = Some(false);
                    }
                    Msg::Exited(code) => {
                        t.worktree_ready = t.worktree.exists();
                        let got_result = t.runner.as_ref().is_some_and(|r| r.got_result);
                        if t.status == Status::Stopped || t.x.signin_card {
                            finished = Some(false);
                        } else if got_result {
                            finished = Some(t.status != Status::Failed);
                        } else {
                            let ok = code == Some(0);
                            if !ok {
                                t.push(
                                    Role::Error,
                                    match code {
                                        Some(c) => {
                                            format!("{} exited with code {c}", t.kind.name())
                                        }
                                        None => format!("{} ended unexpectedly", t.kind.name()),
                                    },
                                );
                            }
                            finished = Some(ok);
                        }
                    }
                }
            }
            if let Some(ok) = finished {
                t.runner = None;
                t.x.stop_at = None;
                t.x.asks.clear();
                if !ok {
                    t.check_limit();
                } else if t.queue.is_empty() && t.x.steps.todo.is_empty() {
                    let ai = workbench::suggest_on(&ctx)
                        .then(|| {
                            let envs = if t.kind == AgentKind::Claude {
                                t.envs.clone()
                            } else {
                                Vec::new()
                            };
                            AgentKind::Claude.find().map(|exe| (exe, envs))
                        })
                        .flatten();
                    t.x.suggest.start(&t.log, ai, &ctx);
                }
                t.refresh_changes();
                t.review.invalidate();
                if t.status != Status::Stopped {
                    t.status = if ok { Status::Idle } else { Status::Failed };
                }
                // the run is over: what it left running in the background stopped with it
                t.x.bg.run_ended(Instant::now());
                t.x.ended_at = Some(chrono::Utc::now().timestamp());
                // the turn's summary card (files, time, cost; Auto-test adds its result)
                t.turn_ends(ok);
                // messages typed meanwhile go next — not into an agent that isn't signed in:
                // they wait for the sign-in (the message that failed goes first)
                if let Some(next) = (!t.x.signin_card).then(|| t.queue.pop_front()).flatten() {
                    if let Some(exe) = t.exe() {
                        t.send(next, exe, &ctx);
                        continue;
                    }
                }
                if t.status == Status::Stopped {
                    tasklinks::failed(t);
                    continue;
                }
                let (files, commits) = t.changes;
                // after a good turn: run the tests (Auto-test), or open the PR (auto PR)
                if ok && files + commits > 0 && !t.plan {
                    if t.x.auto_test && !t.x.test_cmd.trim().is_empty() {
                        t.push(
                            Role::Info,
                            format!("Running the tests: `{}`…", t.x.test_cmd),
                        );
                        let (tx, rx) = channel();
                        let (wt, cmd, envs, ctx2) = (
                            t.worktree.clone(),
                            t.x.test_cmd.clone(),
                            t.envs.clone(),
                            ctx.clone(),
                        );
                        std::thread::spawn(move || {
                            let _ = tx.send(workspace::run_shell(&wt, &cmd, &envs));
                            ctx2.request_repaint();
                        });
                        t.x.testing = Some(rx);
                        continue;
                    }
                    if let Some(a) = t.finish_action() {
                        self.pending.push(a);
                    }
                }
                if ok && !t.plan {
                    tasklinks::finished(t, &mut self.link_events);
                } else if !ok {
                    tasklinks::failed(t);
                }
                self.notes.push((
                    if ok {
                        format!(
                            "{} finished “{}” — {files} file(s) changed, {commits} commit(s)",
                            t.kind.name(),
                            t.title
                        )
                    } else {
                        format!("{} stopped on “{}” — see the chat", t.kind.name(), t.title)
                    },
                    ok,
                    Some(t.id),
                ));
            }
        }
        // steps: the next message once the agent is free
        for t in &mut self.tasks {
            steps::advance(t, &ctx);
            tasklinks::observe(t, &mut self.link_events);
        }
        std::mem::take(&mut self.notes)
    }

    /// What `poll` decided the app should do (auto pull requests …).
    pub fn take_actions(&mut self) -> Vec<TaskAction> {
        std::mem::take(&mut self.pending)
    }

    /// Workspace setup of a repository (saved, or detected).
    pub fn repo_cfg(&self, repo: &Path) -> workspace::RepoCfg {
        self.repo_cfg
            .get(repo)
            .cloned()
            .unwrap_or_else(|| workspace::detect(repo))
    }

    // ------------------------------------------------------------------ task view

    /// The chat with one agent (shown in the main area of the repository tab): the workbench
    /// (`workbench.rs`).
    pub fn task_view(&mut self, ui: &mut egui::Ui, id: u64) -> Vec<TaskAction> {
        workbench::task_view(self, ui, id, false).0
    }

    /// Allow what a chat asks to do (its first permission ask — not a question) from outside
    /// its page (the floating status panel). False = nothing to allow.
    pub fn quick_allow(&mut self, id: u64) -> bool {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        let Some(ask) =
            t.x.asks
                .iter()
                .find(|a| !a.is_question())
                .map(|a| a.id.clone())
        else {
            return false;
        };
        t.answer(&ask, host::Reply::Allow(None));
        true
    }

    /// Stop a chat's turn from outside its page (the floating status panel).
    pub fn quick_stop(&mut self, id: u64) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            if t.runner.is_some() {
                t.stop();
                t.queue.clear();
            }
        }
    }

    /// The same chat in the Dashboard's dialog: no inspector, no terminal. The flag = something
    /// in it asked for the chat's own page (Changes, Files, Preview, the terminal …).
    pub fn task_peek(&mut self, ui: &mut egui::Ui, id: u64) -> (Vec<TaskAction>, bool) {
        workbench::task_view(self, ui, id, true)
    }

    /// Files of a worktree for the attach picker (cached a few seconds).
    fn files_of(&mut self, wt: &Path) -> Vec<String> {
        let fresh = self
            .files
            .get(wt)
            .is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(5));
        if !fresh {
            let list = crate::prompts::tracked_files(wt);
            self.files.insert(wt.to_path_buf(), (Instant::now(), list));
        }
        self.files.get(wt).map(|x| x.1.clone()).unwrap_or_default()
    }
}

/// Top-level list items of a message (a plan's steps), when there are 2–8 of them.
/// Dev only: a made-up page mock-up (a red header, `cols` columns of cards with a button).
#[cfg(debug_assertions)]
fn demo_mockup(w: u32, h: u32, cols: u32) -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([246, 246, 248, 255]));
    let mut fill = |x0: u32, y0: u32, ww: u32, hh: u32, c: [u8; 4]| {
        for y in y0..(y0 + hh).min(h) {
            for x in x0..(x0 + ww).min(w) {
                img.put_pixel(x, y, image::Rgba(c));
            }
        }
    };
    let head = h / 12;
    fill(0, 0, w, head, [210, 58, 58, 255]);
    fill(w / 40, head / 3, w / 6, head / 3, [255, 255, 255, 255]);
    let pad = (w / 40).max(12);
    let cw = (w - pad * (cols + 1)) / cols;
    let ch = (cw * 2 / 3).max(150);
    let mut y = head + pad;
    while y + ch < h {
        for c in 0..cols {
            let x = pad + c * (cw + pad);
            fill(x, y, cw, ch, [255, 255, 255, 255]);
            fill(x + 14, y + 16, cw / 2, 14, [60, 60, 70, 255]);
            fill(x + 14, y + 44, cw - 28, 30, [236, 236, 240, 255]);
            fill(x + 14, y + ch - 50, cw / 3, 34, [210, 58, 58, 255]);
        }
        y += ch + pad;
    }
    img
}

fn plan_steps(text: &str) -> Vec<String> {
    let steps: Vec<String> = crate::markdown::parse(text)
        .into_iter()
        .filter_map(|b| match b {
            crate::markdown::Block::Item(0, _, task, t) if task != Some(true) => Some(t),
            _ => None,
        })
        .collect();
    if (2..=8).contains(&steps.len()) {
        steps
    } else {
        Vec::new()
    }
}

/// Edit the repository's agent instructions (AGENTS.md if there is one, else CLAUDE.md).
fn instructions_action(repo: &Path) -> TaskAction {
    let path = ["CLAUDE.md", "AGENTS.md", ".github/copilot-instructions.md"]
        .iter()
        .map(|f| repo.join(f))
        .find(|p| p.exists())
        .unwrap_or_else(|| repo.join("CLAUDE.md"));
    let starter = "# Notes for AI agents\n\n## Project\n- What this project is, in one line.\n\n## Commands\n- Install: \n- Run: \n- Test: \n\n## Conventions\n- \n";
    TaskAction::EditFile(path, starter.to_string())
}

fn draft_card(
    ui: &mut egui::Ui,
    d: &Draft,
    w: f32,
    start: &mut Option<u64>,
    edit: &mut Option<u64>,
    drop: &mut Option<u64>,
) {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(w - 20.0);
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(first_line(&d.prompt, 90))
                            .strong()
                            .color(p.text_strong),
                    )
                    .wrap(),
                );
                let mut who = std::iter::once(d.kind)
                    .chain(d.also.iter().copied())
                    .map(|k| k.name())
                    .collect::<Vec<_>>()
                    .join(" + ");
                if d.copies > 1 {
                    who.push_str(&format!(" × {}", d.copies));
                }
                if d.mode == StartMode::Terminal {
                    who.push_str(" · terminal");
                }
                if d.auto_pr {
                    who.push_str(" · auto PR");
                }
                ui.label(RichText::new(who).small().color(p.faint));
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("▶ Start").small().color(p.on_accent))
                                .fill(p.accent)
                                .stroke(egui::Stroke::NONE),
                        )
                        .clicked()
                    {
                        *start = Some(d.id);
                    }
                    if ui.small_button("Edit").clicked() {
                        *edit = Some(d.id);
                    }
                    if ui.small_button("×").on_hover_text("Delete").clicked() {
                        *drop = Some(d.id);
                    }
                });
            });
        });
}

fn board_card(ui: &mut egui::Ui, t: &Task, compare: bool, width: f32, out: &mut Vec<BoardAction>) {
    let p = pal(ui);
    let running = t.runner.is_some();
    let (files, commits) = t.changes;
    let border = match t.status {
        Status::Failed => theme::alpha(p.red, 0.6),
        Status::Running => theme::alpha(p.accent, 0.6),
        _ => p.border,
    };
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if t.mode == StartMode::Terminal {
                            "⌨"
                        } else {
                            "✨"
                        })
                        .color(p.accent_hover),
                    );
                    let title = if compare {
                        t.title.split(" · ").skip(1).collect::<Vec<_>>().join(" · ")
                    } else {
                        t.title.clone()
                    };
                    let r = ui.add(
                        egui::Label::new(RichText::new(title).strong().color(p.text_strong))
                            .sense(egui::Sense::click())
                            .truncate(),
                    );
                    if r.clicked() {
                        out.push(BoardAction::Open(t.id));
                    }
                });
                let (txt, c) = if running {
                    let secs = t.started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
                    (
                        format!("working · {}:{:02}", secs / 60, secs % 60),
                        p.accent_hover,
                    )
                } else if let Some(h) = t.hook_label(p) {
                    h
                } else {
                    let (a, b) = status_label(t.status, p);
                    (a.to_string(), b)
                };
                ui.horizontal_wrapped(|ui| {
                    if running {
                        ui.add(egui::Spinner::new().size(11.0));
                    }
                    ui.label(RichText::new(txt).small().color(c));
                    ui.label(
                        RichText::new(format!("· {}", t.kind.name()))
                            .small()
                            .color(p.faint),
                    );
                    if !t.model.is_empty() {
                        ui.label(RichText::new(&t.model).small().color(p.faint));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(if files + commits == 0 {
                            "no changes yet".to_string()
                        } else {
                            format!("{files} file(s) · {commits} commit(s)")
                        })
                        .small()
                        .color(p.subtext),
                    );
                    if t.cost > 0.0 {
                        ui.label(
                            RichText::new(format!("· ${:.2}", t.cost))
                                .small()
                                .color(p.faint),
                        );
                    }
                });
                if let Some(last) = t.log.iter().rev().find(|l| l.role == Role::Agent) {
                    ui.add(
                        egui::Label::new(
                            RichText::new(first_line(&last.text, 120))
                                .small()
                                .color(p.faint),
                        )
                        .truncate(),
                    );
                }
                ui.add_space(4.0);
                let can_merge = !running
                    && !t.x.here
                    && t.worktree_ready
                    && files + commits > 0
                    && t.status != Status::Merged;
                let discard = || {
                    BoardAction::Act(TaskAction::Discard {
                        task: t.id,
                        repo: t.repo.clone(),
                        worktree: t.worktree.clone(),
                        branch: t.branch.clone(),
                    })
                };
                ui.horizontal(|ui| {
                    if ui.small_button("Open").clicked() {
                        out.push(BoardAction::Open(t.id));
                    }
                    if compare {
                        // side by side: the choice is right there
                        if ui
                            .add_enabled(
                                can_merge,
                                egui::Button::new(
                                    RichText::new(format!("Merge into {}", t.base)).small(),
                                ),
                            )
                            .clicked()
                        {
                            out.push(BoardAction::Act(t.merge_action(false)));
                        }
                        if ui
                            .add_enabled(
                                !running && t.worktree_ready,
                                egui::Button::new(RichText::new("Discard…").small()),
                            )
                            .clicked()
                        {
                            out.push(discard());
                        }
                    } else {
                        // Kanban columns are narrow: the rest goes in a menu
                        let more = ui.small_button("⋯");
                        egui::Popup::menu(&more).show(|ui| {
                            if t.status == Status::Merged
                                && ui
                                    .add_enabled(!running, egui::Button::new("Remove from the list"))
                                    .on_hover_text("Its work is merged — the copy and branch go; ⌘K still finds the chat")
                                    .clicked()
                            {
                                out.push(BoardAction::Act(TaskAction::RemoveDone(vec![(
                                    t.id,
                                    t.repo.clone(),
                                    t.worktree.clone(),
                                    t.branch.clone(),
                                )])));
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    can_merge,
                                    egui::Button::new(format!("Merge into {}", t.base)),
                                )
                                .clicked()
                            {
                                out.push(BoardAction::Act(t.merge_action(false)));
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    !running && t.worktree_ready,
                                    egui::Button::new("Discard…"),
                                )
                                .clicked()
                            {
                                out.push(discard());
                                ui.close();
                            }
                        });
                    }
                });
            });
        });
}

fn status_label(s: Status, p: &theme::Palette) -> (&'static str, egui::Color32) {
    match s {
        Status::Running => ("working", p.accent_hover),
        Status::Idle => ("✔ waiting for you", p.green),
        Status::Failed => ("⚠ stopped with an error", p.red),
        Status::Stopped => ("stopped", p.faint),
        Status::Merged => ("✔ merged", p.purple),
    }
}

impl Task {
    fn push(&mut self, role: Role, text: String) {
        self.log.push(Line::new(role, text));
        if self.log.len() > MAX_LOG {
            self.log.drain(..self.log.len() - MAX_LOG);
        }
    }

    fn apply(&mut self, ev: Ev) {
        // whatever the agent's wording, an error that means "sign in first" is the card
        let ev = match ev {
            Ev::Fail(e) if signin::failed_text(&e) => Ev::SignIn(e),
            Ev::Result {
                ok: false,
                text: Some(t),
                cost,
            } if signin::failed_text(&t) => {
                self.apply(Ev::SignIn(t));
                Ev::Result {
                    ok: false,
                    text: None,
                    cost,
                }
            }
            ev => ev,
        };
        match ev {
            // a turn that never reached the model started nothing worth resuming
            Ev::Session(_) if self.x.signin_card => {}
            Ev::Session(id) => self.session = Some(id),
            Ev::SignIn(msg) => self.sign_in_needed(msg),
            Ev::Say(t) => self.push(Role::Agent, t),
            Ev::SayDelta(d) => match self.log.last_mut() {
                Some(l) if l.role == Role::Agent => l.text.push_str(&d),
                _ => self.push(Role::Agent, d),
            },
            Ev::Act(a) => {
                self.x.wb.last_act = Some(Instant::now());
                self.push(Role::Tool, a);
            }
            Ev::Note(n) => self.push(Role::Info, n),
            Ev::Result { ok, text, cost } => {
                if let Some(c) = cost {
                    self.cost += c;
                }
                // Claude repeats its last message as the result; only show new text.
                if let Some(t) = text {
                    let dup = self
                        .log
                        .iter()
                        .rev()
                        .find(|l| l.role == Role::Agent)
                        .is_some_and(|l| l.text.trim() == t.trim());
                    let stopped = self.status == Status::Stopped;
                    if !dup && !(stopped && !ok) {
                        self.push(if ok { Role::Agent } else { Role::Error }, t);
                    }
                }
                if !ok && self.status != Status::Stopped {
                    self.status = Status::Failed;
                }
            }
            Ev::Fail(e) => {
                self.push(Role::Error, e);
                self.status = Status::Failed;
            }
            Ev::Usage(u) => self.add_usage(u),
            Ev::Limit(w) => {
                if w.used >= 100.0 {
                    self.x.limit_hit = w.resets_at.or(Some(0));
                }
                self.add_limit(w);
            }
            Ev::Context(n) => self.x.context.0 = n,
            Ev::Window(n) => self.x.context.1 = n,
            Ev::Compacted {
                before,
                after,
                auto,
            } => {
                self.x.context.0 = after;
                let k = |n: u64| format!("{:.1}k", n as f64 / 1000.0);
                self.push(
                    Role::Info,
                    format!(
                        "{} the conversation: {} → {} tokens",
                        if auto {
                            format!("{} compacted", self.kind.name())
                        } else {
                            "Compacted".into()
                        },
                        k(before),
                        k(after)
                    ),
                );
            }
            Ev::Ask(a) => {
                // a rule of this chat already says yes
                if self.x.allow.iter().any(|r| host::rule_matches(r, &a)) {
                    let line = host::allow_line(&a, &[]);
                    if self
                        .runner
                        .as_ref()
                        .and_then(|r| r.with_io(|io| io.write(&line)))
                        == Some(true)
                    {
                        return;
                    }
                }
                self.x.asks.push(a);
                self.x.asked_at = Some(chrono::Utc::now().timestamp());
            }
            Ev::Taken => {}
            Ev::Bg(b) => {
                // one ended: a line in the conversation where it happened
                if let background::BgEv::Ended {
                    id,
                    status,
                    summary,
                } = &b
                {
                    let what = self
                        .x
                        .bg
                        .tasks
                        .iter()
                        // once: `task_updated` (the status) comes before `task_notification`
                        // (what it says)
                        .find(|t| &t.id == id && t.summary.is_empty())
                        .map(|t| {
                            if t.what.is_empty() {
                                t.id.clone()
                            } else {
                                t.what.clone()
                            }
                        });
                    if let (Some(what), false) = (what, summary.is_empty()) {
                        let mark = match status.as_str() {
                            "completed" => "✔ ",
                            "failed" => "✗ ",
                            _ => "",
                        };
                        // Claude Code's own summary says it all: "Background command "…"
                        // completed (exit code 0)"
                        let line = if summary.to_lowercase().starts_with("background") {
                            format!("{mark}{summary}")
                        } else if summary.contains(what.as_str()) {
                            format!("{mark}Background · {summary}")
                        } else {
                            format!("{mark}Background · {what}: {summary}")
                        };
                        self.push(Role::Info, line);
                    }
                }
                self.x.bg.apply(b, Instant::now());
            }
        }
    }

    /// Answer what the agent asks (a permission, a question) on the turn's open stdin.
    pub(in crate::agents) fn answer(&mut self, id: &str, reply: host::Reply) {
        let Some(i) = self.x.asks.iter().position(|a| a.id == id) else {
            return;
        };
        let ask = self.x.asks.remove(i);
        let (line, note) = match &reply {
            host::Reply::Allow(always) => {
                if let Some(r) = always {
                    if !self.x.allow.contains(r) {
                        self.x.allow.push(r.clone());
                    }
                }
                (
                    host::allow_line(&ask, always.as_slice()),
                    match always {
                        Some(r) => format!("✔ Allowed — and always in this chat: {r}"),
                        None => format!("✔ Allowed: {}", first_line(&ask.what(), 120)),
                    },
                )
            }
            host::Reply::Deny(why) => (
                host::deny_line(&ask, why),
                if why.trim().is_empty() {
                    format!("✗ Said no to: {}", first_line(&ask.what(), 120))
                } else {
                    format!("✗ Said no: {}", first_line(why, 120))
                },
            ),
            host::Reply::Answers(a) => (
                host::answer_line(&ask, a),
                format!(
                    "✔ Answered: {}",
                    a.iter()
                        .map(|(_, v)| v.as_str())
                        .collect::<Vec<_>>()
                        .join(" · ")
                ),
            ),
        };
        let sent = self
            .runner
            .as_ref()
            .and_then(|r| r.with_io(|io| io.write(&line)))
            == Some(true);
        if sent {
            self.push(Role::Info, note);
        } else {
            self.push(
                Role::Error,
                "The agent isn't waiting for that any more.".into(),
            );
        }
    }

    /// The turn failed on a usage / plan limit: carry on by itself when it lifts (the message it
    /// was on again if it never got going, else "carry on").
    fn check_limit(&mut self) {
        if self.log.is_empty() {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let start = workbench::model::turn_start(&self.log).unwrap_or(0);
        let said: Vec<&str> = self.log[start..]
            .iter()
            .filter(|l| matches!(l.role, Role::Error | Role::Agent | Role::Info))
            .map(|l| l.text.as_str())
            .collect();
        let from_text = said.iter().rev().find_map(|t| host::limit_reset(t, now));
        let at = match (from_text, self.x.limit_hit) {
            (Some(Some(t)), _) => t,
            (_, Some(t)) if t > now => t,
            (Some(None), _) | (_, Some(_)) => now + 30 * 60,
            (None, None) => return,
        };
        let worked = self.log[start..].iter().any(|l| l.role == Role::Tool);
        let msg = if worked {
            "The usage limit has lifted — carry on where you left off.".to_string()
        } else {
            workbench::model::split_queued(&self.log[start].text)
                .0
                .trim()
                .to_string()
        };
        if msg.is_empty() {
            return;
        }
        // a minute after it lifts
        self.x.resume_at = Some((at + 60, msg));
    }

    /// Messages typed while it works go straight in (Claude Code's open stdin).
    pub(in crate::agents) fn can_steer(&self) -> bool {
        self.runner
            .as_ref()
            .and_then(|r| r.with_io(|_| ()))
            .is_some()
    }

    /// A message typed while the agent works goes straight in (Claude Code reads it at its next
    /// step). False = this kind of run can't take it: queue it.
    fn steer(&mut self, msg: &str) -> bool {
        // pictures it mentions go into the copy first, as for a message that starts a run
        // (`spawn_run`) — a screenshot sent while it worked used to never reach it
        attach::prepare(&self.worktree, msg, &[]);
        let ok = self
            .runner
            .as_ref()
            .and_then(|r| r.with_io(|io| io.send(msg)))
            == Some(true);
        if ok {
            // its answer is in and only its background tasks run: it takes it at once
            let waiting = self.runner.as_ref().is_some_and(|r| r.idle_since.is_some());
            self.push_meta(
                Role::You,
                msg.to_string(),
                workbench::model::Meta::Via(if waiting {
                    "sent while its background tasks run — they carry on".into()
                } else {
                    "sent while it worked — it reads it at its next step".into()
                }),
            );
        }
        ok
    }

    /// Run the agent with this message (creating the worktree first if needed).
    fn send(&mut self, prompt: String, exe: PathBuf, ctx: &egui::Context) {
        self.x.suggest.clear();
        self.x.resume_at = None;
        self.x.limit_hit = None;
        let log_len = self.log.len();
        self.x.session_before = self.session.clone();
        self.x.signin_card = false;
        self.push(Role::You, prompt.clone());
        self.status = Status::Running;
        self.x.hook = hooks::State::Unknown;
        self.started = Some(Instant::now());
        self.turn_begins();
        let mut resume = self
            .kind
            .can_resume()
            .then(|| self.session.clone())
            .flatten();
        // Fork chat: the first message continues the original chat's session as a new one
        let fork = resume.is_none() && self.x.fork_from.is_some() && self.kind == AgentKind::Claude;
        if fork {
            resume = self.x.fork_from.take();
        }
        let prompt = match self.x.pending_note.take() {
            Some(note) => format!("{note}\n\n{prompt}"),
            None => prompt,
        };
        let spec = RunSpec {
            kind: self.kind,
            exe,
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            base: self.base.clone(),
            create: !self.worktree.exists(),
            prompt,
            resume,
            opts: self.opts(),
            envs: self.envs.clone(),
            setup: self.x.setup.take(),
            checkpoint: Some((self.ref_base(), self.x.checkpoints.len(), log_len)),
            fork,
        };
        self.runner = Some(spawn_run(spec, ctx.clone()));
    }

    /// Read the reviewer agent's output.
    fn poll_review(&mut self) {
        let msgs: Vec<Msg> = match &self.x.reviewer {
            Some(r) => r.rx.try_iter().collect(),
            None => return,
        };
        for m in msgs {
            match m {
                Msg::Ev(Ev::Say(t)) => {
                    if !self.x.review_text.is_empty() {
                        self.x.review_text.push_str("\n\n");
                    }
                    self.x.review_text.push_str(&t);
                }
                Msg::Ev(Ev::SayDelta(d)) => self.x.review_text.push_str(&d),
                Msg::Ev(Ev::Usage(u)) => self.record_turn(&u, self.x.review_kind),
                Msg::Ev(Ev::Result { text: Some(t), .. })
                    if self.x.review_text.trim().is_empty() =>
                {
                    self.x.review_text = t;
                }
                Msg::Ev(Ev::Fail(e)) | Msg::Failed(e) => {
                    self.x.review_text = format!("The review failed: {e}");
                }
                Msg::Exited(_) => {
                    self.x.reviewer = None;
                    self.x.review_busy_since = None;
                }
                _ => {}
            }
        }
    }

    /// Commit, push and open a pull request (a draft unless the ClickUp start bar said
    /// otherwise) — once, when Auto PR is on and no step is still waiting (one by one: after
    /// the last step went well).
    fn auto_pr_action(&mut self) -> Option<TaskAction> {
        if !self.x.auto_pr || self.x.pr_opened || !self.x.steps.todo.is_empty() {
            return None;
        }
        self.x.pr_opened = true;
        let summary = self
            .log
            .iter()
            .rev()
            .find(|l| l.role == Role::Agent)
            .map(|l| l.text.clone())
            .unwrap_or_default();
        let base = self.x.pr_base.clone().unwrap_or_else(|| self.base.clone());
        let draft = !self.x.pr_ready;
        let message = format!(
            "{}\n\nDone with {} in FoxLayers.\n",
            self.title,
            self.kind.name()
        );
        self.push(
            Role::Info,
            format!(
                "Opening a {}pull request into {base}…",
                if draft { "draft " } else { "" }
            ),
        );
        // ClickUp tasks: the task's name (or "ClickUp: 5 tasks (…)"), every task in the body
        if !self.x.links.is_empty() {
            return Some(TaskAction::AutoPr {
                repo: self.repo.clone(),
                worktree: self.worktree.clone(),
                branch: self.branch.clone(),
                base,
                title: crate::clickup::work::pr_title(&self.x.links),
                body: crate::clickup::work::pr_body(&self.x.links, &summary, self.kind.name()),
                message,
                commit_first: self.uncommitted() > 0,
                draft,
                land: self.x.land.clone(),
            });
        }
        let first = self
            .log
            .iter()
            .find(|l| l.role == Role::You)
            .map(|l| l.text.clone())
            .unwrap_or_default();
        let mut body = summary;
        // "Resolve GitHub issue #12: …" (Ask an agent on an issue)
        if let Some(n) = first
            .strip_prefix("Resolve GitHub issue #")
            .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
            .filter(|n| !n.is_empty())
        {
            body.push_str(&format!("\n\nCloses #{n}"));
        }
        body.push_str(&format!(
            "\n\n_Opened by FoxLayers when {} finished._",
            self.kind.name()
        ));
        Some(TaskAction::AutoPr {
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            base,
            title: self.title.clone(),
            body,
            message,
            commit_first: self.uncommitted() > 0,
            draft,
            land: self.x.land.clone(),
        })
    }

    /// Auto PR, else the finish chosen in ClickUp's start bar ("work right on [branch]" /
    /// "merge into [branch]") — once, when no step is still waiting.
    fn finish_action(&mut self) -> Option<TaskAction> {
        if self.x.auto_pr {
            return self.auto_pr_action();
        }
        if self.x.finish_started || !self.x.steps.todo.is_empty() {
            return None;
        }
        let land = self.x.land.clone().filter(|b| !b.trim().is_empty());
        let merge = self
            .x
            .merge_into
            .clone()
            .filter(|b| !b.trim().is_empty() && Some(b) != land.as_ref());
        let what = match (&land, &merge) {
            (Some(l), Some(m)) => format!("Putting the work on {l}, then merging {l} into {m}"),
            (Some(l), None) => format!("Putting the work on {l}"),
            (None, Some(m)) => format!("Merging {} into {m}", self.branch),
            (None, None) => return None,
        };
        self.x.finish_started = true;
        let push = self.x.merge_push;
        self.push(
            Role::Info,
            format!("{what}{}…", if push { " and pushing" } else { "" }),
        );
        Some(TaskAction::Finish {
            task: self.id,
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            message: format!(
                "{}\n\nDone with {} in FoxLayers.\n",
                self.title,
                self.kind.name()
            ),
            land,
            merge,
            push,
        })
    }

    /// Name for this chat's checkpoint refs.
    fn ref_base(&self) -> String {
        format!(
            "chat-{}-{}",
            self.id,
            sanitize(&self.branch.replace('/', "-"))
        )
    }

    /// Ask a second agent to review this chat's changes (read-only).
    fn start_review(&mut self, kind: AgentKind, ctx: &egui::Context) -> Result<(), String> {
        let exe = kind
            .find()
            .ok_or_else(|| format!("{} isn't installed", kind.name()))?;
        let diff = review_diff(&self.worktree, &self.base);
        if diff.trim().is_empty() {
            return Err("No changes to review yet".into());
        }
        let task = self
            .log
            .iter()
            .find(|l| l.role == Role::You)
            .map(|l| l.text.clone())
            .unwrap_or_default();
        let prompt = format!(
            "You are reviewing changes another AI coding agent made for this task:\n<task>\n{task}\n</task>\n\n\
             Report only real problems: bugs, missed edge cases, security issues, broken or missing tests, \
             things that don't do what the task asked. For each one: `path:line` — the problem — the fix. \
             Most important first, at most 12. No praise, no summary of what's fine. Don't edit any file. \
             If you find nothing worth fixing, answer exactly: LGTM\n\nThe changes (diff against {}):\n{}",
            self.base,
            crate::aicommit::cut_text(&diff, 80_000)
        );
        let spec = RunSpec {
            kind,
            exe,
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            base: self.base.clone(),
            create: false,
            prompt,
            resume: None,
            opts: RunOpts {
                run_commands: false,
                model: String::new(),
                plan: true,
                effort: String::new(),
            },
            envs: self.envs.clone(),
            setup: None,
            checkpoint: None,
            fork: false,
        };
        self.x.reviewer = Some(spawn_run(spec, ctx.clone()));
        self.x.review_kind = Some(kind);
        self.x.review_text.clear();
        self.x.review_busy_since = Some(Instant::now());
        Ok(())
    }

    /// The agent program to run for this chat.
    fn exe(&self) -> Option<PathBuf> {
        self.x
            .exe
            .clone()
            .filter(|p| p.exists())
            .or_else(|| self.kind.find())
    }

    fn opts(&self) -> RunOpts {
        RunOpts {
            run_commands: self.run_commands,
            model: self.model.clone(),
            plan: self.plan,
            effort: self.x.effort.clone(),
        }
    }

    /// Send a message now, or queue it while the agent is busy.
    fn say(&mut self, msg: String, ctx: &egui::Context) {
        // `/login`, and commands only the agent's own interface has: FoxLayers does them
        if let Some(l) = signin::local(self.kind, &msg) {
            if self.local_command(&msg, l, ctx) {
                return;
            }
        }
        // an empty chat is named after its first message
        if self.title == NEW_CHAT && !self.log.iter().any(|l| l.role == Role::You) {
            let t = first_line(&msg, 60);
            if !t.is_empty() {
                self.title = t;
            }
        }
        if self.creating.is_some() {
            // its copy of the repository is still being made (empty chat): send it then
            self.queue.push_back(msg.clone());
            self.push(
                Role::You,
                format!("{msg}\n(queued — sent when its copy of the repository is ready)"),
            );
        } else if self.runner.is_some() {
            if !self.steer(&msg) {
                self.queue.push_back(msg.clone());
                self.push(
                    Role::You,
                    format!("{msg}\n(queued — sent when the agent finishes this step)"),
                );
            }
        } else if let Some(exe) = self.exe() {
            self.send(msg, exe, ctx);
        } else {
            self.push(
                Role::Error,
                format!("{} isn't installed any more.", self.kind.name()),
            );
        }
    }

    /// A message FoxLayers answers itself (`signin::local`). False = send it as usual after all
    /// (a terminal-only command while a turn runs waits its turn; the agent's answer then
    /// offers its interface).
    fn local_command(&mut self, msg: &str, l: signin::Local, ctx: &egui::Context) -> bool {
        let name = self.kind.name();
        match l {
            signin::Local::Login if clis::auth(self.kind).is_some() => {
                self.push(Role::You, msg.trim().to_string());
                self.push(
                    Role::Info,
                    format!("Signing in to {name} — finish it in the Sign in window."),
                );
                self.x.signin_request = true;
                ctx.request_repaint();
                true
            }
            // no login command we know: its own interface has `/login`
            signin::Local::Login | signin::Local::Terminal(_) => {
                if self.runner.is_some() || self.creating.is_some() || !self.worktree.exists() {
                    return false;
                }
                let cmd = match l {
                    signin::Local::Terminal(c) => c,
                    signin::Local::Login => "/login".to_string(),
                };
                self.push(Role::You, msg.trim().to_string());
                if cmd.starts_with("/logout") {
                    signin::forget(self.kind, &self.envs);
                }
                match self.open_agent_terminal(ctx, Some(&cmd)) {
                    Ok(()) => self.push(
                        Role::Info,
                        format!(
                            "{cmd} only works in {name}'s own interface — it's open in the terminal, on this chat's conversation."
                        ),
                    ),
                    Err(e) => self.push(Role::Error, e),
                }
                true
            }
        }
    }

    /// The agent isn't signed in: say so once a turn — a card with Sign in (`convo.rs`) —, keep
    /// the session it had, remember what to send again, and stop a CLI that keeps retrying.
    fn sign_in_needed(&mut self, msg: String) {
        self.status = Status::Failed;
        if self.x.signin_card {
            return;
        }
        self.x.signin_card = true;
        self.session = self.x.session_before.clone();
        self.x.signin_retry = self
            .log
            .iter()
            .rev()
            .find(|l| l.role == Role::You)
            .map(|l| workbench::model::split_queued(&l.text).0.trim().to_string())
            .filter(|m| !m.is_empty());
        signin::learn(self.kind, &self.envs, signin::State::Out);
        self.push_meta(Role::Error, msg, workbench::model::Meta::SignIn);
        // Codex tries five times over ten seconds or more — no retry fixes this
        if let Some(r) = &self.runner {
            if let Ok(mut c) = r.child.lock() {
                if let Some(child) = c.as_mut() {
                    let _ = child.kill();
                }
            }
        }
    }

    /// Signed in now: send the message that failed again.
    fn resend_after_sign_in(&mut self, ctx: &egui::Context) {
        let msg = self.x.signin_retry.take().or_else(|| {
            workbench::model::sign_in_pending(&self.log)
                .map(|(_, m)| m)
                .filter(|m| !m.is_empty())
        });
        if let Some(msg) = msg {
            self.x.steps.resume_after_retry();
            self.say_via(msg, "sent again after signing in".into(), ctx);
        }
    }

    /// The agent's own interface in the Terminal tab (resuming this chat's session).
    fn open_agent_terminal(
        &mut self,
        ctx: &egui::Context,
        first: Option<&str>,
    ) -> Result<(), String> {
        let exe = self
            .exe()
            .ok_or_else(|| format!("{} isn't installed", self.kind.name()))?;
        let resume = self
            .kind
            .can_resume()
            .then(|| self.session.clone())
            .flatten();
        let line = self
            .kind
            .interactive_line(&exe, resume.as_deref(), first, &self.opts());
        // Claude Code hooks / Codex notify → "Needs you" (hooks.rs)
        let line = hooks::terminal_line(self.kind, &line, &exe, &self.envs);
        self.run.envs = self.envs.clone();
        self.pane = Pane::Terminal;
        self.run
            .focus_or_start(&self.worktree, ctx, self.kind.name(), &line)
    }

    fn stop(&mut self) {
        if let Some(r) = &self.runner {
            // Claude Code: stop the turn cleanly (it ends with a result); a second Stop kills
            let again = self.status == Status::Stopped;
            let interrupted = !again && r.with_io(|io| io.interrupt()) == Some(true);
            if interrupted {
                self.x.stop_at = Some(Instant::now());
            } else {
                if let Ok(mut c) = r.child.lock() {
                    if let Some(child) = c.as_mut() {
                        let _ = child.kill();
                    }
                }
            }
            self.x.asks.clear();
            if !again {
                self.status = Status::Stopped;
                self.push(Role::Info, "Stopped.".into());
            }
        }
    }

    /// Push & PR, if the main repository has a remote.
    fn push_action(&self) -> Option<TaskAction> {
        let repo = git2::Repository::open(&self.repo).ok()?;
        let names = repo.remotes().ok()?;
        let mut names: Vec<String> = names.iter().flatten().flatten().map(String::from).collect();
        names.sort_by_key(|n| n != "origin");
        let remote = names.into_iter().next()?;
        let url = repo
            .find_remote(&remote)
            .ok()?
            .url()
            .ok()
            .map(String::from)
            .unwrap_or_default();
        let compare_url = crate::github::repo_slug(&url).map(|slug| {
            format!(
                "https://github.com/{slug}/compare/{}...{}?expand=1",
                self.base, self.branch
            )
        });
        Some(TaskAction::PushPr {
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            remote,
            message: format!(
                "{}\n\nDone with {} in FoxLayers.\n",
                self.title,
                self.kind.name()
            ),
            commit_first: self.uncommitted() > 0,
            compare_url,
            base: self.base.clone(),
            title: self.title.clone(),
        })
    }

    /// Start the project's test script in a terminal of the agent's copy.
    fn run_tests(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let tasks = crate::runner::detect(&self.worktree);
        let t = tasks
            .iter()
            .find(|t| t.label == "test" || t.label.starts_with("test"))
            .or_else(|| tasks.iter().find(|t| t.label.contains("test")))
            .ok_or(
                "No test script found (package.json \"test\", cargo test, make test, go test)",
            )?;
        // shown in the chat inspector's terminal
        self.x.wb.reveal_term = true;
        self.run.envs = self.envs.clone();
        self.run
            .start(&self.worktree, ctx, &t.label, Some(&t.command))
    }

    /// What its Changes are compared with: the base branch's merge-base, or — right in the
    /// project's folder — the commit it started on.
    pub(crate) fn review_base(&self) -> String {
        match (&self.x.here, &self.x.here_start) {
            (true, Some(start)) => start.clone(),
            _ => self.base.clone(),
        }
    }

    fn merge_action(&self, squash: bool) -> TaskAction {
        TaskAction::Merge {
            task: self.id,
            repo: self.repo.clone(),
            worktree: self.worktree.clone(),
            branch: self.branch.clone(),
            message: format!(
                "{}\n\nDone with {} in FoxLayers.\n",
                self.title,
                self.kind.name()
            ),
            commit_first: self.uncommitted() > 0,
            squash,
        }
    }

    fn uncommitted(&self) -> usize {
        git::Repo::open(&self.worktree)
            .and_then(|r| r.status())
            .map(|s| s.staged.len() + s.unstaged.len())
            .unwrap_or(0)
    }

    /// Count changed files in the worktree and commits on the branch.
    fn refresh_changes(&mut self) {
        let files = self.uncommitted();
        let since = self.review_base();
        let commits = git2::Repository::open(&self.worktree)
            .ok()
            .and_then(|r| {
                let head = r.head().ok()?.target()?;
                let base = r.revparse_single(&since).ok()?.peel_to_commit().ok()?.id();
                r.graph_ahead_behind(head, base).ok().map(|(a, _)| a)
            })
            .unwrap_or(0);
        self.changes = (files, commits);
    }
}

struct RunSpec {
    kind: AgentKind,
    exe: PathBuf,
    repo: PathBuf,
    worktree: PathBuf,
    branch: String,
    base: String,
    create: bool,
    prompt: String,
    resume: Option<String>,
    opts: RunOpts,
    /// Profile environment (config folder of the CLI).
    envs: Vec<(String, String)>,
    /// Copy files / install first (a new copy).
    setup: Option<workspace::Setup>,
    /// Take a checkpoint first: (ref name base, number, chat lines before the message).
    checkpoint: Option<(String, usize, usize)>,
    /// `resume` is another chat's session: fork it (Claude Code `--fork-session`).
    fork: bool,
}

/// Everything a chat changed since its base: `git diff <merge-base>` plus new files.
fn review_diff(worktree: &Path, base: &str) -> String {
    let run = |args: &[&str]| -> String {
        let out = git::run_git(
            worktree,
            &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
            None,
        );
        // run_git prefixes the command line
        out.text
            .lines()
            .filter(|l| !l.starts_with("$ "))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mb = run(&["merge-base", "HEAD", base]);
    let mb = mb.trim();
    let mut diff = run(&[
        "diff",
        "--no-color",
        "--no-ext-diff",
        if mb.is_empty() { base } else { mb },
    ]);
    for f in run(&["ls-files", "-o", "--exclude-standard"])
        .lines()
        .take(40)
    {
        if let Ok(text) = std::fs::read_to_string(worktree.join(f)) {
            diff.push_str(&format!("\n--- /dev/null\n+++ b/{f} (new file)\n"));
            for l in text.lines().take(400) {
                diff.push_str(&format!("+{l}\n"));
            }
        }
    }
    diff
}

fn profile_env(profiles: &[Profile], name: Option<&str>, kind: AgentKind) -> Vec<(String, String)> {
    name.and_then(|n| profiles.iter().find(|p| p.name == n && p.kind == kind))
        .map(|p| p.env())
        .unwrap_or_default()
}

/// A project's current branch ("HEAD" when detached) and the commit it's on (libgit2).
fn head_of(repo: &Path) -> (String, Option<String>) {
    let Ok(r) = git2::Repository::open(repo) else {
        return ("HEAD".into(), None);
    };
    let Ok(h) = r.head() else {
        return ("HEAD".into(), None);
    };
    let name = if r.head_detached().unwrap_or(false) {
        "HEAD".to_string()
    } else {
        h.shorthand().unwrap_or("HEAD").to_string()
    };
    (name, h.target().map(|o| o.to_string()))
}

/// Bring the branch a chat starts from up to date with its remote first, so a chat (and the
/// pull request it opens) never starts on a stale `develop`: fetch it, then fast-forward the
/// local branch without checking it out — or, where it's checked out, pull it when that folder
/// is clean. Returns the ref to start from and a note for the chat. Offline, without an
/// upstream, or with local commits not pushed: the local branch as it is.
fn refresh_base(repo: &Path, base: &str) -> (String, Option<String>) {
    let git = |args: &[&str]| {
        let out = git::run_git_ext(
            repo,
            &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
            None,
            true,
        );
        let text: String = out
            .text
            .lines()
            .filter(|l| !l.starts_with("$ "))
            .collect::<Vec<_>>()
            .join("\n");
        (out.ok, text.trim().to_string())
    };
    let keep = || (base.to_string(), None);
    // a local branch with an upstream ("origin/develop")
    let (ok, upstream) = git(&[
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        &format!("{base}@{{upstream}}"),
    ]);
    if !ok || upstream.is_empty() || !upstream.contains('/') {
        return keep();
    }
    let (remote, branch) = upstream.split_once('/').unwrap_or(("origin", base));
    let (fetched, _) = git(&["fetch", "--quiet", remote, branch]);
    if !fetched {
        return (
            base.to_string(),
            Some(format!(
                "Couldn't fetch {upstream} (offline?) — started from your local {base}."
            )),
        );
    }
    let (_, counts) = git(&[
        "rev-list",
        "--left-right",
        "--count",
        &format!("{base}...{upstream}"),
    ]);
    let mut it = counts
        .split_whitespace()
        .map(|n| n.parse::<usize>().unwrap_or(0));
    let (ahead, behind) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
    if behind == 0 {
        return keep();
    }
    let newer = if behind == 1 {
        "1 newer commit".to_string()
    } else {
        format!("{behind} newer commits")
    };
    if ahead > 0 {
        return (
            base.to_string(),
            Some(format!(
                "Your {base} has commits that aren't on {upstream} (and {upstream} has {newer}) — started from your local {base}."
            )),
        );
    }
    // not checked out: move the local branch on (fast-forward only)
    let (moved, _) = git(&["fetch", "--quiet", ".", &format!("{upstream}:{base}")]);
    if moved {
        return (
            base.to_string(),
            Some(format!("Pulled {base} first — {newer} from {upstream}.")),
        );
    }
    // checked out here: pull it when the folder is clean, else start from the remote's
    let (_, head) = git(&["rev-parse", "--abbrev-ref", "HEAD"]);
    let (_, dirty) = git(&["status", "--porcelain", "--untracked-files=no"]);
    if head == base && dirty.is_empty() {
        let (pulled, _) = git(&["merge", "--ff-only", "--quiet", &upstream]);
        if pulled {
            return (
                base.to_string(),
                Some(format!("Pulled {base} first — {newer} from {upstream}.")),
            );
        }
    }
    (
        upstream.clone(),
        Some(format!(
            "{base} is checked out with changes — started from {upstream} ({newer} than yours)."
        )),
    )
}

/// `git worktree add -b <branch> <dir> <base>` for an agent's copy of the repository.
fn create_worktree(repo: &Path, dir: &Path, branch: &str, base: &str) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = git::run_git(
        repo,
        &[
            "worktree".into(),
            "add".into(),
            "-b".into(),
            branch.to_string(),
            dir.display().to_string(),
            base.to_string(),
        ],
        None,
    );
    if out.ok {
        Ok(())
    } else {
        Err(format!(
            "Could not create the agent's worktree:\n{}",
            out.text
        ))
    }
}

fn spawn_run(spec: RunSpec, ctx: egui::Context) -> Runner {
    let (tx, rx) = channel::<Msg>();
    let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let slot = child.clone();
    // Claude Code keeps its stdin for the turn (host.rs)
    let stream = spec.kind == AgentKind::Claude;
    let io = stream.then(|| Arc::new(Mutex::new(host::Io::default())));
    let io2 = io.clone();
    std::thread::spawn(move || {
        let send = |tx: &Sender<Msg>, m: Msg| {
            let _ = tx.send(m);
            ctx.request_repaint();
        };
        if spec.create {
            // start from the base as it is on the remote now
            let (base, note) = refresh_base(&spec.repo, &spec.base);
            if let Some(n) = note {
                send(&tx, Msg::Ev(Ev::Note(n)));
            }
            if let Err(e) = create_worktree(&spec.repo, &spec.worktree, &spec.branch, &base) {
                send(&tx, Msg::Failed(e));
                return;
            }
        }
        if let Some(setup) = &spec.setup {
            send(
                &tx,
                Msg::Ev(Ev::Note("Setting up the agent's copy…".into())),
            );
            match setup.apply(&spec.worktree, &spec.envs) {
                Ok(note) if !note.is_empty() => send(&tx, Msg::Ev(Ev::Note(note))),
                Ok(_) => {}
                // carry on: the agent can often fix a failed install itself
                Err(e) => send(&tx, Msg::Ev(Ev::Note(e))),
            }
        }
        // images mentioned in the message go into the copy (kept out of git)
        let extra: &[&str] = if spec.kind == AgentKind::Aider {
            &[".aider*"]
        } else {
            &[]
        };
        attach::prepare(&spec.worktree, &spec.prompt, extra);
        if let Some((base, n, log_len)) = &spec.checkpoint {
            match checkpoint::take(&spec.worktree, base, *n, *log_len) {
                Ok(cp) => send(&tx, Msg::Checkpoint(cp)),
                Err(e) => send(&tx, Msg::Stderr(format!("(no checkpoint: {e})"))),
            }
        }
        let (mut cmd, stdin_text) = spec.kind.command_fork(
            &spec.exe,
            &spec.prompt,
            &spec.worktree,
            spec.resume.as_deref(),
            &spec.opts,
            spec.fork,
        );
        if spec.kind == AgentKind::Claude {
            cmd.args(hooks::claude_args(&spec.envs));
        }
        cmd.current_dir(&spec.worktree)
            .stdin(if stdin_text.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(p) = shellenv::path() {
            cmd.env("PATH", p);
        }
        for (k, v) in &spec.envs {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut c = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                send(
                    &tx,
                    Msg::Failed(format!("Could not start {}: {e}", spec.kind.name())),
                );
                return;
            }
        };
        if let (Some(text), Some(mut stdin)) = (stdin_text, c.stdin.take()) {
            match &io2 {
                Some(io) => {
                    if let Ok(mut g) = io.lock() {
                        *g = host::Io::new(stdin);
                        if g.write(&text) {
                            g.sent = 1;
                        }
                    }
                }
                None => {
                    let _ = stdin.write_all(text.as_bytes());
                }
            }
        }
        let stdout = c.stdout.take();
        let stderr = c.stderr.take();
        if let Ok(mut s) = slot.lock() {
            *s = Some(c);
        }
        if let Some(err) = stderr {
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let line = line.trim().to_string();
                    if !line.is_empty() {
                        let _ = tx.send(Msg::Stderr(line));
                        ctx.request_repaint();
                    }
                }
            });
        }
        if let Some(out) = stdout {
            // Claude Code's background tasks running now: while any does, its stdin stays open
            // after the turn's result, so a message typed meanwhile goes straight in (a new turn
            // in this same run, the tasks carry on) instead of waiting for them all to end
            let mut bg: Vec<String> = Vec::new();
            // its last result is in and nothing new was taken since
            let mut idle = false;
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                for ev in parse_line(spec.kind, &line, &spec.worktree) {
                    if let Some(io) = &io2 {
                        if let Ok(mut g) = io.lock() {
                            match &ev {
                                Ev::Taken => {
                                    g.took();
                                    idle = false;
                                }
                                // the turn is over unless a message typed meanwhile is still
                                // to be read (that one runs next, in this same run) or
                                // background tasks still run
                                Ev::Result { .. } => {
                                    idle = true;
                                    if bg.is_empty() {
                                        g.result();
                                    }
                                }
                                Ev::Bg(b) => {
                                    match b {
                                        background::BgEv::Running(set) => {
                                            bg = set.iter().map(|t| t.id.clone()).collect();
                                        }
                                        background::BgEv::Ended { id, .. } => {
                                            bg.retain(|x| x != id);
                                        }
                                    }
                                    // the last one ended while it waited: done with stdin
                                    if idle && bg.is_empty() {
                                        g.result();
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    send(&tx, Msg::Ev(ev));
                }
            }
        }
        if let Some(io) = &io2 {
            let left: Vec<String> = io
                .lock()
                .map(|mut g| {
                    g.close();
                    g.steered.drain(..).collect()
                })
                .unwrap_or_default();
            if !left.is_empty() {
                send(&tx, Msg::Unread(left));
            }
        }
        let code = slot
            .lock()
            .ok()
            .and_then(|mut s| s.take())
            .and_then(|mut c| c.wait().ok())
            .and_then(|st| st.code());
        send(&tx, Msg::Exited(code));
    });
    Runner {
        rx,
        child,
        got_result: false,
        idle_since: None,
        io,
    }
}

/// `fix-the-login-timeout-k3f2` from the first words of the prompt.
pub fn slug(prompt: &str, id: u64) -> String {
    let words: Vec<String> = prompt
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5)
        .map(|w| w.to_lowercase())
        .collect();
    let mut base = words.join("-");
    base.truncate(40);
    let base = base.trim_matches('-');
    let tag = format!("{:x}", (id * 2654435761) % 0xffff);
    if base.is_empty() {
        format!("task-{tag}")
    } else {
        format!("{base}-{tag}")
    }
}

fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-');
    if s.is_empty() {
        "repo".into()
    } else {
        s.to_string()
    }
}

fn path_hash(p: &Path) -> u64 {
    p.to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::git::Op;

    #[test]
    fn slugs() {
        assert!(
            slug("Fix the login timeout bug, please!", 1).starts_with("fix-the-login-timeout-bug-")
        );
        assert!(slug("แก้บั๊ก login", 2).starts_with("login-"));
        assert!(slug("ภาษาไทยล้วน", 3).starts_with("task-"));
    }

    #[test]
    fn parses_claude_stream() {
        let cwd = Path::new("/w");
        let k = AgentKind::Claude;
        assert_eq!(
            parse_line(
                k,
                r#"{"type":"system","subtype":"init","session_id":"abc","model":"x"}"#,
                cwd
            ),
            vec![Ev::Session("abc".into())]
        );
        assert_eq!(
            parse_line(
                k,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","name":"Edit","input":{"file_path":"/w/src/a.rs"}},{"type":"tool_use","name":"Bash","input":{"command":"cargo test\nmore"}}]}}"#,
                cwd
            ),
            vec![
                Ev::Say("Looking.".into()),
                Ev::Act("Edit src/a.rs".into()),
                Ev::Act("$ cargo test".into())
            ]
        );
        assert_eq!(
            parse_line(
                k,
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.25,"session_id":"abc"}"#,
                cwd
            ),
            vec![
                Ev::Session("abc".into()),
                Ev::Result {
                    ok: true,
                    text: Some("Done.".into()),
                    cost: Some(0.25)
                }
            ]
        );
        assert_eq!(
            parse_line(k, "plain text", cwd),
            vec![Ev::Note("plain text".into())]
        );
    }

    #[test]
    fn parses_codex_and_generic_events() {
        let cwd = Path::new("/w");
        assert_eq!(
            parse_line(
                AgentKind::Codex,
                r#"{"type":"thread.started","thread_id":"t1"}"#,
                cwd
            ),
            vec![Ev::Session("t1".into())]
        );
        assert_eq!(
            parse_line(
                AgentKind::Codex,
                r#"{"type":"item.started","item":{"type":"command_execution","command":"ls"}}"#,
                cwd
            ),
            vec![Ev::Act("$ ls".into())]
        );
        assert_eq!(
            parse_line(
                AgentKind::Codex,
                r#"{"type":"item.completed","item":{"type":"agent_message","text":"Hi"}}"#,
                cwd
            ),
            vec![Ev::Say("Hi".into())]
        );
        assert_eq!(
            parse_line(
                AgentKind::Hermes,
                r#"{"type":"text_delta","delta":"He"}"#,
                cwd
            ),
            vec![Ev::SayDelta("He".into())]
        );
        assert_eq!(
            parse_line(
                AgentKind::Hermes,
                r#"{"type":"tool_call","name":"terminal","args":{"command":"ls -la"}}"#,
                cwd
            ),
            vec![Ev::Act("terminal: ls -la".into())]
        );
        assert_eq!(
            parse_line(
                AgentKind::Hermes,
                r#"{"type":"final","response":"All set","session_id":"s9"}"#,
                cwd
            ),
            vec![
                Ev::Session("s9".into()),
                Ev::Result {
                    ok: true,
                    text: Some("All set".into()),
                    cost: None
                }
            ]
        );

        // real Hermes v0.23 stream-json lines
        let h = AgentKind::Hermes;
        assert!(parse_line(
            h,
            r#"{"type": "system", "subtype": "init", "model": "", "session_id": "", "timestamp": 1}"#,
            cwd
        )
        .is_empty());
        assert_eq!(
            parse_line(
                h,
                r#"{"type": "tool_use", "name": "terminal", "tool_call_id": "t1", "input": {"command": "ls"}}"#,
                cwd
            ),
            vec![Ev::Act("terminal: ls".into())]
        );
        assert!(parse_line(
            h,
            r#"{"type": "tool_result", "name": "terminal", "tool_call_id": "t1", "output": "{}", "is_error": false}"#,
            cwd
        )
        .is_empty());
        assert_eq!(
            parse_line(
                h,
                r#"{"type": "text", "text": "\n\n1", "timestamp": 2}"#,
                cwd
            ),
            vec![Ev::Say("1".into())]
        );
        assert_eq!(
            parse_line(
                h,
                r#"{"type": "result", "session_id": "local-abc", "exit_code": 0, "text": "1", "tokens": {"input": 5}}"#,
                cwd
            ),
            vec![
                Ev::Session("local-abc".into()),
                Ev::Result {
                    ok: true,
                    text: Some("1".into()),
                    cost: None
                }
            ]
        );
        assert_eq!(
            parse_line(
                h,
                r#"{"type": "result", "session_id": "local-abc", "exit_code": 1, "text": "boom"}"#,
                cwd
            )[1],
            Ev::Result {
                ok: false,
                text: Some("boom".into()),
                cost: None
            }
        );
    }

    /// The whole pipeline with a stand-in agent: worktree on a new branch, the CLI run there
    /// with the prompt on stdin, its JSON lines turned into chat lines, the follow-up resumed.
    /// Saved state from before split panes / steps existed still loads (missing fields default).
    #[test]
    fn saved_tasks_from_older_versions_still_load() {
        let old = serde_json::json!({
            "id": 7, "kind": "Claude", "title": "t", "repo": "/r", "worktree": "/w",
            "branch": "agent/t", "base": "main", "run_commands": true, "status": "Idle",
            "session": null
        });
        let t: SavedTask = serde_json::from_value(old).expect("old saved task loads");
        assert!(t.steps.is_empty());
        assert_eq!(t.panes, panes::Layout::default());
        assert!(t.clickup.is_empty());
        // before the ClickUp start bar's pull request: a draft into the chat's base
        assert_eq!(t.pr_base, None);
        assert!(!t.pr_ready);
        // before "Work right on" / "Merge into"
        assert!(t.land.is_none() && t.merge_into.is_none() && !t.merge_push && !t.finish_started);
        // a ClickUp link saved by a newer version, with fields missing, loads too
        let newer = serde_json::json!({
            "id": 8, "kind": "Codex", "title": "t", "repo": "/r", "worktree": "/w",
            "branch": "cu/DEV-1-x", "base": "main", "run_commands": true, "status": "Idle",
            "session": null, "steps": ["second"], "clickup": [{"id": "86a", "key": "DEV-1"}]
        });
        let t: SavedTask = serde_json::from_value(newer).expect("saved task with links loads");
        assert_eq!(t.clickup[0].key, "DEV-1");
        assert!(!t.clickup[0].tick && t.clickup[0].items.is_empty());
        assert!(t.clickup[0].done_to.is_empty() && !t.clickup[0].pr && !t.clickup[0].done_moved);
        // chat lines: older ones have no `meta`; the workbench's turn cards round-trip
        let lines = serde_json::json!([
            {"role": "You", "text": "hi"},
            {"role": "Info", "text": "Turn done · 3s", "meta": {"Turn": {"secs": 3, "files": 1}}},
            {"role": "You", "text": "next", "meta": {"Via": "step 2 of 2 · sent automatically"}}
        ]);
        let log: Vec<Line> = serde_json::from_value(lines).expect("lines load");
        assert!(log[0].meta.is_none());
        assert!(
            matches!(&log[1].meta, Some(workbench::model::Meta::Turn(s)) if s.secs == 3 && s.files == 1)
        );
        let back = serde_json::to_value(&log).unwrap();
        assert!(
            back[0].get("meta").is_none(),
            "no meta written for plain lines"
        );
        let again: Vec<Line> = serde_json::from_value(back).unwrap();
        assert_eq!(again[2].meta, log[2].meta);
    }

    /// Claude Code's background tasks through a real run (a stand-in CLI printing what 2.1.330
    /// prints): after its answer the run waits on them — the chat says so, the overview counts
    /// them —, one ends with a line in the chat, the agent carries on, and the run ends with
    /// nothing left running.
    #[test]
    #[cfg(unix)]
    fn background_tasks_show_while_the_run_waits_on_them() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let go = bin.path().join("go");
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
IFS= read -r line
echo '{{"type":"system","subtype":"init","session_id":"sess-b"}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"tu1","name":"Bash","input":{{"command":"sleep 4; echo bg-done","description":"Run delayed echo in background","run_in_background":true}}}}]}}}}'
echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[{{"task_id":"bv1","run_id":"r1","task_type":"local_bash","description":"Run delayed echo in background"}}]}}'
echo '{{"type":"system","subtype":"task_started","task_id":"bv1","tool_use_id":"tu1","description":"Run delayed echo in background","is_backgrounded":true,"task_type":"local_bash"}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"started"}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"started","session_id":"sess-b"}}'
while [ ! -f '{go}' ]; do sleep 0.05; done
echo '{{"type":"system","subtype":"task_updated","task_id":"bv1","patch":{{"status":"completed","end_time":1797270653802}}}}'
echo '{{"type":"system","subtype":"task_notification","task_id":"bv1","tool_use_id":"tu1","status":"completed","output_file":"/tmp/x","summary":"Background command \"Run delayed echo in background\" completed (exit code 0)"}}'
echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[]}}'
echo '{{"type":"system","subtype":"init","session_id":"sess-b"}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"It finished."}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"It finished.","session_id":"sess-b"}}'
"#,
                go = go.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "run something in the background".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        let task = |a: &Agents| a.tasks.iter().find(|t| t.id == id).unwrap().x.bg.running();
        // its answer is in, the run goes on: waiting on the background task
        let mut waiting = None;
        for _ in 0..1200 {
            agents.poll();
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            waiting = t.waiting_on_background();
            if waiting.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            waiting.as_deref(),
            Some("waiting on 1 background task · Run delayed echo in background")
        );
        let ws = agents.workspaces();
        let w = ws.iter().find(|w| w.id == id).unwrap();
        assert_eq!((w.bg, w.group), (1, overview::Group::Working));
        assert_eq!(agents.pulses()[&id].doing, waiting.unwrap());
        // it ends; the agent carries on; the run ends
        std::fs::write(&go, "").unwrap();
        for _ in 0..1200 {
            agents.poll();
            if agents
                .tasks
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .runner
                .is_none()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert!(t.runner.is_none(), "the run ended");
        assert_eq!(task(&agents), 0);
        assert_eq!(t.x.bg.tasks.len(), 1);
        assert_eq!(t.x.bg.tasks[0].state, background::State::Done);
        assert!(
            t.log.iter().any(|l| l.role == Role::Info
                && l.text
                    == "✔ Background command \"Run delayed echo in background\" completed (exit code 0)"),
            "a line where it ended"
        );
        assert!(t
            .log
            .iter()
            .any(|l| l.role == Role::Agent && l.text == "It finished."));
        assert_eq!(t.status, Status::Idle);
        let ws = agents.workspaces();
        assert_eq!(ws.iter().find(|w| w.id == id).unwrap().bg, 0);
    }

    /// While only its background tasks keep the run going, a message typed in goes straight in
    /// (a new turn in the same run — the tasks carry on); once the last one ended and the agent
    /// answered, its stdin is closed so the run can end.
    #[test]
    #[cfg(unix)]
    fn a_message_goes_in_while_background_tasks_run() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let go = bin.path().join("go");
        let exe = bin.path().join("claude");
        // its stdin: the first message, then ours typed while the dev server runs, then EOF —
        // a stdin left open would keep it waiting (the run would never end)
        std::fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
IFS= read -r line
echo '{{"type":"system","subtype":"init","session_id":"sess-m"}}'
echo '{{"type":"user","isReplay":true,"message":{{"role":"user","content":"start the dev server"}}}}'
echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[{{"task_id":"dev1","task_type":"local_bash","description":"Start the dev server"}}]}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"server is up"}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"server is up","session_id":"sess-m"}}'
IFS= read -r line || exit 3
echo '{{"type":"user","isReplay":true,"message":{{"role":"user","content":"add a footer"}}}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"footer added"}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"footer added","session_id":"sess-m"}}'
while [ ! -f '{go}' ]; do sleep 0.05; done
echo '{{"type":"system","subtype":"task_notification","task_id":"dev1","status":"killed","summary":"Background command \"Start the dev server\" was stopped"}}'
echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[]}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"footer added","session_id":"sess-m"}}'
while IFS= read -r line; do :; done
"#,
                go = go.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "start the dev server".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        let poll_until = |agents: &mut Agents, what: &str, ok: &dyn Fn(&Task) -> bool| {
            for _ in 0..1200 {
                agents.poll();
                if ok(agents.tasks.iter().find(|t| t.id == id).unwrap()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("never got: {what}");
        };
        poll_until(&mut agents, "waiting on the dev server", &|t| {
            t.waiting_on_background().is_some()
        });
        // typed now: it goes straight in, not into the queue
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        assert!(t.can_steer(), "its stdin is still open");
        t.say("add a footer".into(), &ctx);
        assert!(t.queue.is_empty(), "not queued");
        assert!(t.log.iter().any(|l| l.role == Role::You
            && l.text == "add a footer"
            && matches!(&l.meta, Some(workbench::model::Meta::Via(v)) if v.contains("background tasks run"))));
        poll_until(&mut agents, "the answer to it", &|t| {
            t.log
                .iter()
                .any(|l| l.role == Role::Agent && l.text == "footer added")
        });
        // still in the same run, the server still runs
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert!(t.runner.is_some());
        assert_eq!(t.x.bg.running(), 1);
        // the server stops → the agent's last word → stdin closed → the run ends
        std::fs::write(&go, "").unwrap();
        poll_until(&mut agents, "the run's end", &|t| t.runner.is_none());
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Idle, "{:?}", t.log);
        assert!(t.queue.is_empty());
    }

    /// Steps run one after another; a failing step pauses the rest.
    #[test]
    #[cfg(unix)]
    fn steps_are_sent_in_order_and_pause_on_failure() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
IFS= read -r line
prompt=$(printf '%s' "$line" | sed -e 's/^.*"text":"//' -e 's/","type":"text".*$//' -e 's/\\n/\
/g' -e 's/\\"/"/g')
case "$prompt" in *boom*) echo "it broke" >&2; exit 1;; esac
echo '{"type":"system","subtype":"init","session_id":"sess-s"}'
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"Got: %s"}]}}\n' "$prompt"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"sess-s"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "one".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        {
            let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
            t.x.steps.todo = vec!["two".into(), "boom".into(), "four".into()];
            t.x.steps.running = true;
        }
        let said = |agents: &Agents| -> Vec<String> {
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            t.log
                .iter()
                .filter(|l| l.role == Role::Agent && l.text.starts_with("Got:"))
                .map(|l| l.text.clone())
                .collect()
        };
        for _ in 0..1200 {
            agents.poll();
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            if !t.x.steps.running && t.runner.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(
            said(&agents),
            ["Got: one", "Got: two"],
            "boom failed, four not sent"
        );
        assert_eq!(t.status, Status::Failed);
        assert_eq!(t.x.steps.todo, ["four"]);
        assert!(t.x.steps.paused.is_some(), "paused with a reason");

        // ▶ goes on with the rest
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        t.x.steps.running = true;
        t.x.steps.paused = None;
        for _ in 0..1200 {
            agents.poll();
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            if !t.x.steps.running && t.runner.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(said(&agents), ["Got: one", "Got: two", "Got: four"]);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert!(t.x.steps.todo.is_empty() && !t.x.steps.running);
        // the workbench: each message Steps sent says so, every turn ends with a summary card
        use workbench::model::{Meta, Outcome};
        let via: Vec<String> = t
            .log
            .iter()
            .filter(|l| l.role == Role::You)
            .filter_map(|l| match &l.meta {
                Some(Meta::Via(v)) => Some(v.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            via.len(),
            3,
            "two, boom and four were sent by Steps: {via:?}"
        );
        assert!(via[0].starts_with("step 2 of "), "{via:?}");
        let cards: Vec<Outcome> = t
            .log
            .iter()
            .filter_map(|l| match &l.meta {
                Some(Meta::Turn(s)) => Some(s.outcome),
                _ => None,
            })
            .collect();
        assert_eq!(
            cards,
            [Outcome::Done, Outcome::Done, Outcome::Failed, Outcome::Done],
            "one card per turn"
        );
        let _ = Op::AgentCleanup {
            worktree: t.worktree.display().to_string(),
            branch: t.branch.clone(),
            delete_branch: true,
        }
        .run(r);
    }

    #[test]
    fn last_model_is_per_agent() {
        let last = vec![
            (AgentKind::Claude, "claude-sonnet-5-5".to_string()),
            (AgentKind::Codex, String::new()),
            (AgentKind::Claude, "claude-opus-5-5".to_string()),
        ];
        assert_eq!(last_model(&last, AgentKind::Claude), "claude-opus-5-5");
        assert_eq!(last_model(&last, AgentKind::Codex), "");
        assert_eq!(
            last_model(&last, AgentKind::Gemini),
            "",
            "never picked: default"
        );
    }

    /// New chat with no first message: an empty chat whose copy is made right away; the first
    /// message (even typed while the copy is being made) runs the agent with the picked model.
    #[test]
    #[cfg(unix)]
    fn empty_chat_waits_for_the_first_message() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
IFS= read -r line
prompt=$(printf '%s' "$line" | sed -e 's/^.*"text":"//' -e 's/","type":"text".*$//' -e 's/\\n/\
/g' -e 's/\\"/"/g')
echo "$*" > args.txt
echo '{"type":"system","subtype":"init","session_id":"sess-9"}'
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"Got: %s"}]}}\n' "$prompt"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"sess-9"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "  ".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: "claude-opus-5-5".into(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        assert!(t.runner.is_none(), "nothing runs until you write");
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.title, NEW_CHAT);
        assert!(t.creating.is_some(), "its copy is being made right away");
        t.say("fix the login bug".into(), &ctx);
        assert_eq!(
            t.title, "fix the login bug",
            "named after the first message"
        );
        for _ in 0..800 {
            agents.poll();
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            if t.worktree_ready && t.runner.is_none() && t.queue.is_empty() && t.session.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert!(
            t.log
                .iter()
                .any(|l| l.role == Role::Agent && l.text == "Got: fix the login bug"),
            "{:?}",
            t.log.iter().map(|l| &l.text).collect::<Vec<_>>()
        );
        let args = std::fs::read_to_string(t.worktree.join("args.txt")).unwrap();
        assert!(args.contains("--model claude-opus-5-5"), "{args}");
        let _ = Op::AgentCleanup {
            worktree: t.worktree.display().to_string(),
            branch: t.branch.clone(),
            delete_branch: true,
        }
        .run(r);
    }

    /// A chat starts from its base as it is on the remote: the local branch is moved on
    /// (not checked out) or pulled (checked out, clean); local commits keep it as it is.
    #[test]
    fn the_base_is_pulled_before_a_chat_starts() {
        let dir = tempfile::tempdir().unwrap();
        let sh = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let remote = dir.path().join("remote.git");
        let me = dir.path().join("me");
        let other = dir.path().join("other");
        sh(
            dir.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        sh(
            dir.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                me.to_str().unwrap(),
            ],
        );
        std::fs::write(me.join("a.txt"), "a\n").unwrap();
        sh(&me, &["add", "."]);
        sh(&me, &["commit", "-q", "-m", "first"]);
        sh(&me, &["push", "-q", "origin", "main"]);
        sh(&me, &["branch", "develop"]);
        sh(&me, &["push", "-q", "-u", "origin", "develop"]);
        // someone else moves develop and main on
        sh(
            dir.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        sh(&other, &["checkout", "-q", "develop"]);
        std::fs::write(other.join("b.txt"), "b\n").unwrap();
        sh(&other, &["add", "."]);
        sh(&other, &["commit", "-q", "-m", "new on develop"]);
        sh(&other, &["push", "-q", "origin", "develop"]);
        sh(&other, &["checkout", "-q", "main"]);
        std::fs::write(other.join("c.txt"), "c\n").unwrap();
        sh(&other, &["add", "."]);
        sh(&other, &["commit", "-q", "-m", "new on main"]);
        sh(&other, &["push", "-q", "origin", "main"]);
        let theirs = |b: &str| sh(&other, &["rev-parse", b]);
        // develop isn't checked out here: moved on in place
        let (base, note) = refresh_base(&me, "develop");
        assert_eq!(base, "develop");
        assert!(note
            .unwrap()
            .starts_with("Pulled develop first — 1 newer commit"));
        assert_eq!(sh(&me, &["rev-parse", "develop"]), theirs("develop"));
        // main is checked out and clean: pulled
        let (base, note) = refresh_base(&me, "main");
        assert_eq!(base, "main");
        assert!(note.is_some());
        assert_eq!(sh(&me, &["rev-parse", "HEAD"]), theirs("main"));
        // up to date: nothing to say
        assert_eq!(refresh_base(&me, "main"), ("main".to_string(), None));
        // a branch without an upstream: as it is
        sh(&me, &["branch", "local-only"]);
        assert_eq!(
            refresh_base(&me, "local-only"),
            ("local-only".to_string(), None)
        );
        // local commits not pushed: kept, with a note
        std::fs::write(other.join("d.txt"), "d\n").unwrap();
        sh(&other, &["add", "."]);
        sh(&other, &["commit", "-q", "-m", "more"]);
        sh(&other, &["push", "-q", "origin", "main"]);
        std::fs::write(me.join("e.txt"), "e\n").unwrap();
        sh(&me, &["add", "."]);
        sh(&me, &["commit", "-q", "-m", "mine"]);
        let (base, note) = refresh_base(&me, "main");
        assert_eq!(base, "main");
        assert!(note.unwrap().contains("aren't on origin/main"));
    }

    /// Claude Code as FoxLayers' host sees it (host.rs): a permission prompt answered from the
    /// chat, a message typed while it works read in the same turn, the context it fills.
    #[test]
    #[cfg(unix)]
    fn claude_runs_ask_and_take_messages_while_they_work() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        // a stand-in `claude` speaking stream-json both ways, like 2.1.330 does
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
IFS= read -r first
echo "$*" > args.txt
echo '{"type":"system","subtype":"init","session_id":"sess-h"}'
echo '{"type":"user","isReplay":true,"message":{"content":[{"type":"text","text":"go"}]}}'
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch made.txt"},"description":"Make a file"}}'
IFS= read -r answer
case "$answer" in *'"behavior":"allow"'*) touch made.txt;; esac
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"made it"}],"usage":{"input_tokens":5,"cache_read_input_tokens":1000,"cache_creation_input_tokens":0,"output_tokens":3}},"parent_tool_use_id":null}'
IFS= read -r steer
printf '%s' "$steer" > steer.txt
echo '{"type":"user","isReplay":true,"message":{"content":[{"type":"text","text":"also"}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"sess-h","modelUsage":{"claude-x":{"contextWindow":200000}}}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "go".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: true,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        let until = |agents: &mut Agents, what: &str, f: &dyn Fn(&Task) -> bool| {
            for _ in 0..400 {
                agents.poll();
                if f(agents.tasks.iter().find(|t| t.id == id).unwrap()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("never got: {what}");
        };
        // it asks before running a command: the chat waits on you
        until(&mut agents, "the permission prompt", &|t| {
            !t.x.asks.is_empty()
        });
        {
            let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
            assert_eq!(t.x.asks[0].tool, "Bash");
            assert_eq!(t.x.asks[0].what(), "touch made.txt");
            assert_eq!(overview::classify(t.signals()), overview::Group::NeedsYou);
            let wt = t.worktree.clone();
            let args = std::fs::read_to_string(wt.join("args.txt")).unwrap();
            assert!(
                args.contains("--input-format stream-json --permission-prompt-tool stdio"),
                "{args}"
            );
        }
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        t.answer("r1", host::Reply::Allow(Some("Bash(touch:*)".into())));
        assert!(t.x.asks.is_empty());
        assert_eq!(t.x.allow, ["Bash(touch:*)"]);
        // its answer came, and it's still working: a message typed now goes straight in
        until(&mut agents, "the answer", &|t| t.x.context.0 == 1005);
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        assert!(t.can_steer());
        t.say("also check the docs".into(), &ctx);
        assert!(
            t.queue.is_empty(),
            "not queued: it reads it at its next step"
        );
        assert!(matches!(
            &t.log.last().unwrap().meta,
            Some(workbench::model::Meta::Via(v)) if v.contains("while it worked")
        ));
        until(&mut agents, "the end of the turn", &|t| t.runner.is_none());
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Idle);
        assert!(t.worktree.join("made.txt").exists(), "allowed, so it ran");
        let steer = std::fs::read_to_string(t.worktree.join("steer.txt")).unwrap();
        assert!(steer.contains("also check the docs"), "{steer}");
        assert_eq!(t.x.context, (1005, 200_000));
        assert!(t
            .log
            .iter()
            .any(|l| l.text.starts_with("✔ Allowed — and always in this chat")));
        assert!(t.queue.is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn fake_agent_runs_in_its_own_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);

        // a fake `claude`: echoes its arguments and stdin, edits a file, prints stream-json
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            r#"#!/bin/sh
IFS= read -r line
prompt=$(printf '%s' "$line" | sed -e 's/^.*"text":"//' -e 's/","type":"text".*$//' -e 's/\\n/\
/g' -e 's/\\"/"/g')
echo "$*" > args.txt
echo "agent was here" > agent.txt
echo '{"type":"system","subtype":"init","session_id":"sess-1"}'
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"Got: %s"},{"type":"tool_use","name":"Write","input":{"file_path":"%s/agent.txt"}}]}}
' "$prompt" "$PWD"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.5,"session_id":"sess-1"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "make a file".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        assert!(agents
            .tasks
            .iter()
            .any(|t| t.id == id && t.runner.is_some()));
        assert!(agents.tasks[0].worktree.starts_with(wt_root.path()));
        let wait = |agents: &mut Agents| {
            for _ in 0..800 {
                agents.poll();
                if !agents.any_running() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("the fake agent did not finish");
        };
        wait(&mut agents);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(
            t.status,
            Status::Idle,
            "{:?}",
            t.log.iter().map(|l| &l.text).collect::<Vec<_>>()
        );
        assert_eq!(t.session.as_deref(), Some("sess-1"));
        assert!(t
            .log
            .iter()
            .any(|l| l.role == Role::Agent && l.text == "Got: make a file"));
        assert!(t
            .log
            .iter()
            .any(|l| l.role == Role::Tool && l.text == "Write agent.txt"));
        assert!((t.cost - 0.5).abs() < 1e-9);
        assert_eq!(
            std::fs::read_to_string(t.worktree.join("agent.txt")).unwrap(),
            "agent was here\n"
        );
        assert!(
            !r.join("agent.txt").exists(),
            "the user's own folder is untouched"
        );
        assert_eq!(
            t.changes.0, 2,
            "agent.txt and args.txt are new in the worktree"
        );
        let args = std::fs::read_to_string(t.worktree.join("args.txt")).unwrap();
        assert!(
            args.contains("--permission-mode acceptEdits") && !args.contains("--resume"),
            "{args}"
        );

        // a reply resumes the same session in the same worktree
        let worktree = t.worktree.clone();
        let t = agents.tasks.iter_mut().find(|t| t.id == id).unwrap();
        t.send("and another".into(), exe.clone(), &ctx);
        wait(&mut agents);
        let args = std::fs::read_to_string(worktree.join("args.txt")).unwrap();
        assert!(args.contains("--resume sess-1"), "{args}");

        // Discard removes the worktree and its branch
        let out = Op::AgentCleanup {
            worktree: worktree.display().to_string(),
            branch: format!("agent/{}", worktree.file_name().unwrap().to_string_lossy()),
            delete_branch: true,
        }
        .run(r);
        assert!(out.ok, "{}", out.text);
    }

    #[test]
    #[cfg(unix)]
    fn several_runs_start_as_one_group_with_their_own_copies() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.com"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ] {
            let out = git::run_git(
                r,
                &a.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        }
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            "#!/bin/sh\nIFS= read -r line\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        agents.new_task = Some(NewTask {
            here: false,
            repo: r.to_path_buf(),
            repo_name: "demo".into(),
            base: "main".into(),
            prompt: "try it".into(),
            kind: AgentKind::Claude,
            also: Vec::new(),
            copies: 2,
            mode: StartMode::Chat,
            run_commands: false,
            model: "haiku".into(),
            plan: false,
            profile: None,
            auto_pr: false,
            installed: vec![(AgentKind::Claude, Some(exe))],
            focus: false,
            target: None,
        });
        agents.start_new();
        assert_eq!(agents.tasks.len(), 2);
        let g = agents.tasks[0].group;
        assert!(g.is_some() && agents.tasks.iter().all(|t| t.group == g));
        assert_eq!(agents.tasks[1].title, "try it · Claude Code #2");
        assert_ne!(agents.tasks[0].worktree, agents.tasks[1].worktree);
        assert!(agents.tasks.iter().all(|t| t.model == "haiku"));
        assert!(agents.show_board);
        for _ in 0..800 {
            agents.poll();
            if !agents.any_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(agents
            .tasks
            .iter()
            .all(|t| t.worktree.exists() && t.status == Status::Idle));
    }

    #[test]
    #[cfg(unix)]
    fn auto_test_sends_failures_back_until_they_pass_and_checkpoints_each_turn() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.com"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ] {
            let out = git::run_git(
                r,
                &a.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        }
        // a fake agent: first turn writes broken.txt; when told the tests failed, writes fixed.txt
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            "#!/bin/sh\nIFS= read -r in\ncase \"$in\" in *'tests failed'*) echo ok > fixed.txt;; *) echo x > broken.txt;; esac\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut cfg = HashMap::new();
        cfg.insert(
            r.to_path_buf(),
            workspace::RepoCfg {
                test: "test -f fixed.txt".into(),
                ..Default::default()
            },
        );
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            cfg,
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "make it".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: true,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe,
        );
        agents.tasks[0].x.auto_test = true;
        for _ in 0..400 {
            agents.poll();
            if !agents.any_running()
                && agents.tasks[0]
                    .log
                    .iter()
                    .any(|l| l.text.starts_with("✔ Tests pass"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        let log: Vec<&str> = t.log.iter().map(|l| l.text.as_str()).collect();
        assert!(
            log.iter().any(|l| l.starts_with("✗ Tests failed")),
            "{log:#?}"
        );
        assert!(
            log.iter().any(|l| l.starts_with("✔ Tests pass")),
            "{log:#?}"
        );
        assert!(t.worktree.join("fixed.txt").exists());
        // the turn cards carry the test results; the fix request says Auto-test sent it
        use workbench::model::Meta;
        let tests: Vec<bool> = t
            .log
            .iter()
            .filter_map(|l| match &l.meta {
                Some(Meta::Turn(s)) => s.tests.map(|x| x.ok),
                _ => None,
            })
            .collect();
        assert_eq!(tests, [false, true], "{log:#?}");
        assert!(t.log.iter().any(|l| matches!(&l.meta,
            Some(Meta::Via(v)) if v.starts_with("auto-test · try 1 of 3"))));
        // one checkpoint per message (the first one and the "tests failed" one)
        assert_eq!(t.x.checkpoints.len(), 2, "{log:#?}");
        // tests pass → Auto PR asks the app to push and open the pull request
        let acts = agents.take_actions();
        assert!(matches!(acts.as_slice(), [TaskAction::AutoPr { .. }]));
    }

    #[test]
    fn interactive_lines_with_a_first_message() {
        let d = RunOpts::default();
        let exe = Path::new("/usr/bin/claude");
        assert_eq!(
            AgentKind::Claude.interactive_line(exe, None, None, &d),
            "/usr/bin/claude"
        );
        assert_eq!(
            AgentKind::Claude.interactive_line(exe, Some("s1"), Some("fix it's bug"), &d),
            "/usr/bin/claude --resume s1 'fix it'\\''s bug'"
        );
        let o = RunOpts {
            model: "opus".into(),
            plan: true,
            run_commands: false,
            ..Default::default()
        };
        assert_eq!(
            AgentKind::Claude.interactive_line(exe, None, Some("go"), &o),
            "/usr/bin/claude --model opus --permission-mode plan go"
        );
        let h = Path::new("/bin/hermes");
        assert_eq!(
            AgentKind::Hermes.interactive_line(h, None, Some("  "), &d),
            "/bin/hermes chat"
        );
        assert_eq!(
            AgentKind::Hermes.interactive_line(h, Some("s9"), Some("add tests"), &d),
            "/bin/hermes chat --resume s9 -q 'add tests'"
        );
        assert_eq!(
            AgentKind::Codex.interactive_line(Path::new("codex"), None, Some("go"), &d),
            "codex go"
        );
        // agents without a plan mode are told in the first message
        let line = AgentKind::Codex.interactive_line(Path::new("codex"), None, Some("go"), &o);
        assert!(line.starts_with("codex -m opus 'Plan only"), "{line}");
    }

    #[test]
    fn headless_commands_carry_model_plan_and_permissions() {
        let args = |k: AgentKind, o: &RunOpts| {
            let (c, _) = k.command(Path::new("x"), "hi", Path::new("/w"), Some("s"), o);
            c.get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let o = RunOpts {
            run_commands: true,
            model: "sonnet".into(),
            plan: false,
            ..Default::default()
        };
        assert_eq!(
            args(AgentKind::Claude, &o),
            "-p --output-format stream-json --verbose --input-format stream-json --permission-prompt-tool stdio --replay-user-messages --permission-mode auto --model sonnet --resume s"
        );
        let plan = RunOpts {
            plan: true,
            ..o.clone()
        };
        assert!(args(AgentKind::Claude, &plan).contains("--permission-mode plan"));
        // plan mode never runs Hermes with --yolo
        assert!(args(AgentKind::Hermes, &o).contains("--yolo"));
        assert!(!args(AgentKind::Hermes, &plan).contains("--yolo"));
        let (_, stdin) =
            AgentKind::Hermes.command(Path::new("x"), "hi", Path::new("/w"), None, &plan);
        assert!(stdin.unwrap().starts_with("Plan only"));
        // Codex: sandboxed to the copy (codex-cli 0.17x has no --full-auto), resumes its thread
        assert_eq!(
            args(AgentKind::Codex, &o),
            "exec --json --sandbox workspace-write --skip-git-repo-check -m sonnet -C /w resume s hi"
        );
    }

    /// A chat with nothing in it, for tests that don't run anything.
    fn new_task(id: u64) -> Task {
        Task {
            id,
            kind: AgentKind::Hermes,
            title: "t".into(),
            repo: PathBuf::new(),
            worktree: PathBuf::new(),
            branch: String::new(),
            base: String::new(),
            run_commands: false,
            status: Status::Running,
            session: None,
            log: Vec::new(),
            cost: 0.0,
            changes: (0, 0),
            worktree_ready: false,
            queue: VecDeque::new(),
            input: String::new(),
            started: None,
            runner: None,
            pane: Pane::Chat,
            run: crate::runner::RunPanel::embedded(Vec::new()),
            model: String::new(),
            plan: false,
            profile: None,
            envs: Vec::new(),
            group: None,
            review: Default::default(),
            renaming: None,
            mode: StartMode::Chat,
            launch: None,
            creating: None,
            x: Extra::default(),
        }
    }

    #[test]
    fn delete_asks_only_when_work_would_be_lost() {
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let repo = tempfile::tempdir().unwrap();
        let copy = tempfile::tempdir().unwrap();
        for d in [repo.path(), copy.path()] {
            let ok = std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(d)
                .status()
                .unwrap();
            assert!(ok.success());
        }
        let mut t = new_task(7);
        t.status = Status::Idle;
        t.repo = repo.path().to_path_buf();
        t.worktree = copy.path().to_path_buf();
        t.branch = "agent/x".into();
        agents.tasks.push(t);
        let asks = |a: Option<TaskAction>| matches!(a, Some(TaskAction::Discard { .. }));
        // no commits, nothing uncommitted: deleted at once
        assert!(matches!(
            agents.delete_action(7),
            Some(TaskAction::RemoveDone(ref l)) if l.len() == 1 && l[0].0 == 7
        ));
        // commits that aren't merged: it asks
        agents.tasks[0].changes = (0, 2);
        assert!(asks(agents.delete_action(7)));
        // merged: at once again
        agents.tasks[0].status = Status::Merged;
        assert!(!asks(agents.delete_action(7)));
        // a file not committed in its copy: it asks
        std::fs::write(copy.path().join("new.txt"), "x").unwrap();
        assert!(asks(agents.delete_action(7)));
        // the file gone again, no commits: at once
        std::fs::remove_file(copy.path().join("new.txt")).unwrap();
        agents.tasks[0].changes = (0, 0);
        agents.tasks[0].status = Status::Idle;
        assert!(!asks(agents.delete_action(7)));
        assert!(agents.delete_action(99).is_none());
    }

    #[test]
    fn deltas_join_into_one_message() {
        let mut t = new_task(1);
        t.status = Status::Running;
        t.apply(Ev::SayDelta("Hel".into()));
        t.apply(Ev::SayDelta("lo".into()));
        t.apply(Ev::Result {
            ok: true,
            text: Some("Hello".into()),
            cost: Some(0.1),
        });
        assert_eq!(
            t.log.len(),
            1,
            "the result repeats the message and is not shown twice"
        );
        assert_eq!(t.log[0].text, "Hello");
        assert!((t.cost - 0.1).abs() < 1e-9);
    }

    #[test]
    fn not_signed_in_is_a_card_not_an_answer() {
        let cwd = Path::new("/tmp");
        // Claude Code 2.1.330 without a sign-in (stream-json, as it printed it)
        let a = r#"{"type":"assistant","message":{"id":"x","model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Not logged in · Please run /login"}]},"session_id":"s1","error":"authentication_failed"}"#;
        assert!(matches!(
            parse_line(AgentKind::Claude, a, cwd).as_slice(),
            [Ev::SignIn(t)] if t == "Not logged in · Please run /login"
        ));
        // other synthetic messages stay what they were
        let b = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#;
        assert!(matches!(
            parse_line(AgentKind::Claude, b, cwd).as_slice(),
            [Ev::Say(_)]
        ));
        // Codex 0.172 without a sign-in: its retries say 401 — no retry fixes that
        let c = r#"{"type":"error","message":"Reconnecting... 2/5 (unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: wss://api.openai.com/v1/responses, cf-ray: a1)"}"#;
        let ev = parse_line(AgentKind::Codex, c, cwd);
        assert!(matches!(ev.as_slice(), [Ev::Fail(m)] if signin::failed_text(m)));
        // any other reconnect is a faint note, not an error that fails the turn
        let d = r#"{"type":"error","message":"Reconnecting... 1/5 (stream disconnected before completion)"}"#;
        assert!(matches!(
            parse_line(AgentKind::Codex, d, cwd).as_slice(),
            [Ev::Note(_)]
        ));
        let e = r#"{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Falling back from WebSockets to HTTPS transport. stream closed"}}"#;
        assert!(matches!(
            parse_line(AgentKind::Codex, e, cwd).as_slice(),
            [Ev::Note(_)]
        ));
    }

    #[test]
    #[cfg(unix)]
    fn a_chat_that_isnt_signed_in_asks_and_sends_again() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        // a fake `claude`: the first time not signed in (Claude Code 2.1's own lines, exit 1),
        // then signed in
        let bin = tempfile::tempdir().unwrap();
        let mark = bin.path().join("signed-in");
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
IFS= read -r line
if [ ! -f '{mark}' ]; then
  touch '{mark}'
  echo '{{"type":"system","subtype":"init","session_id":"s-out"}}'
  echo '{{"type":"assistant","message":{{"model":"<synthetic>","content":[{{"type":"text","text":"Not logged in · Please run /login"}}]}},"session_id":"s-out","error":"authentication_failed"}}'
  echo '{{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","session_id":"s-out"}}'
  exit 1
fi
echo '{{"type":"system","subtype":"init","session_id":"s-in"}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-in"}}'
"#,
                mark = mark.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.create(
            NewTask {
                here: false,
                repo: r.to_path_buf(),
                repo_name: "demo".into(),
                base: "main".into(),
                prompt: "make a file".into(),
                kind: AgentKind::Claude,
                also: Vec::new(),
                copies: 1,
                mode: StartMode::Chat,
                run_commands: false,
                model: String::new(),
                plan: false,
                profile: None,
                auto_pr: false,
                installed: Vec::new(),
                focus: false,
                target: None,
            },
            exe.clone(),
        );
        let wait = |agents: &mut Agents| {
            for _ in 0..800 {
                agents.poll();
                if !agents.any_running() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("the fake agent did not finish");
        };
        wait(&mut agents);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Failed);
        // one card (the assistant line and the result say the same), no "answer", no exit code
        let cards: Vec<&Line> = t
            .log
            .iter()
            .filter(|l| matches!(l.meta, Some(workbench::model::Meta::SignIn)))
            .collect();
        assert_eq!(cards.len(), 1, "{:?}", t.log);
        assert_eq!(cards[0].text, "Not logged in · Please run /login");
        assert!(!t.log.iter().any(|l| l.role == Role::Agent), "{:?}", t.log);
        assert!(!t.log.iter().any(|l| l.text.contains("exited with code")));
        // nothing reached the model: no session to resume; the message waits to go again
        assert_eq!(t.session, None);
        assert_eq!(t.x.signin_retry.as_deref(), Some("make a file"));
        // signed in (the window says so): it goes again, by itself
        agents.after_sign_in(id, &ctx);
        wait(&mut agents);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Idle, "{:?}", t.log);
        assert_eq!(t.session.as_deref(), Some("s-in"));
        assert!(t.x.signin_retry.is_none());
        let again = t.log.iter().rev().find(|l| l.role == Role::You).unwrap();
        assert_eq!(again.text, "make a file");
        assert_eq!(
            workbench::model::via(again).as_deref(),
            Some("sent again after signing in")
        );
    }

    #[test]
    fn login_typed_in_a_chat_opens_the_sign_in_instead() {
        let mut t = new_task(1);
        t.kind = AgentKind::Claude;
        let ctx = egui::Context::default();
        t.say("/login".into(), &ctx);
        assert!(t.x.signin_request);
        assert!(t.runner.is_none(), "nothing goes to the headless agent");
        assert_eq!(t.log[0].role, Role::You);
        assert_eq!(t.log[0].text, "/login");
        // `/compact` runs headless as usual (not a local command)
        assert_eq!(signin::local(AgentKind::Claude, "/compact"), None);
    }
}
