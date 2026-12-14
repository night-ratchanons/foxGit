//! The newer agent CLIs — Gemini CLI, Cursor CLI, OpenCode, GitHub Copilot CLI, Amp, Aider —
//! and custom agents (`custom.rs`): how each runs headless for one chat turn (flags, prompt,
//! resume), its own interface in the terminal, and its output lines → chat events.
//!
//! Flags and event shapes are taken from each CLI's docs / source as of late 2026 (none of
//! them is installed on the machine this was written on — see the tests' notes):
//! - Gemini CLI: `gemini -o stream-json -p …` (init / message / tool_use / tool_result /
//!   error / result), `-r <session>`, `--approval-mode`, `GEMINI_CLI_HOME`.
//! - Cursor CLI: `cursor-agent -p --output-format stream-json` (Claude-like system / assistant /
//!   tool_call / result), `--resume <chat>`, `--force` to apply edits, `CURSOR_CONFIG_DIR`.
//!   (Cursor became "Grok Build" on 2026-11-30; the `cursor-agent` CLI still ships.)
//! - OpenCode v2: `opencode run --format json` (step_start / text / tool_use / step_finish
//!   with tokens and cost / error), `-s <session>`, `--auto`, `-f <file>`, `OPENCODE_CONFIG_DIR`.
//! - Copilot CLI: `copilot -p … --output-format=json` (session.start / assistant.message /
//!   tool.execution_* / result), `--resume=<id>`, `--allow-all-tools`, `COPILOT_HOME`.
//! - Amp: `amp -x --stream-json` (Claude Code compatible), `amp threads continue <T-id>`.
//! - Aider: no JSON output — plain text (`--message … --no-pretty --no-stream`).

use super::{first_line, s, short_path, AgentKind, Ev, RunOpts};
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

pub(super) fn name(k: AgentKind) -> &'static str {
    match k {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
        AgentKind::Hermes => "Hermes",
        AgentKind::Gemini => "Gemini CLI",
        AgentKind::Cursor => "Cursor CLI",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Copilot => "Copilot CLI",
        AgentKind::Amp => "Amp",
        AgentKind::Aider => "Aider",
        AgentKind::Custom(id) => super::custom::name(id),
    }
}

pub(super) fn program(k: AgentKind) -> &'static str {
    match k {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Hermes => "hermes",
        AgentKind::Gemini => "gemini",
        AgentKind::Cursor => "cursor-agent",
        AgentKind::OpenCode => "opencode",
        AgentKind::Copilot => "copilot",
        AgentKind::Amp => "amp",
        AgentKind::Aider => "aider",
        AgentKind::Custom(_) => "",
    }
}

pub(super) fn install_url(k: AgentKind) -> &'static str {
    match k {
        AgentKind::Claude => "https://www.anthropic.com/claude-code",
        AgentKind::Codex => "https://github.com/openai/codex",
        AgentKind::Hermes => "https://github.com/NousResearch/hermes-agent",
        AgentKind::Gemini => "https://github.com/google-gemini/gemini-cli",
        AgentKind::Cursor => "https://cursor.com/cli",
        AgentKind::OpenCode => "https://opencode.ai",
        AgentKind::Copilot => "https://github.com/github/copilot-cli",
        AgentKind::Amp => "https://ampcode.com",
        AgentKind::Aider => "https://aider.chat/docs/install.html",
        AgentKind::Custom(_) => "",
    }
}

/// One-line install command shown when a CLI is missing.
pub fn install_hint(k: AgentKind) -> &'static str {
    match k {
        AgentKind::Claude => "npm install -g @anthropic-ai/claude-code",
        AgentKind::Codex => "npm install -g @openai/codex",
        AgentKind::Hermes => "pipx install hermes-agent",
        AgentKind::Gemini => "npm install -g @google/gemini-cli",
        AgentKind::Cursor => "curl https://cursor.com/install -fsS | bash",
        AgentKind::OpenCode => "curl -fsSL https://opencode.ai/v2/install | bash",
        AgentKind::Copilot => "npm install -g @github/copilot",
        AgentKind::Amp => "curl -fsSL https://ampcode.com/install.sh | bash",
        AgentKind::Aider => "curl -LsSf https://aider.chat/install.sh | sh",
        AgentKind::Custom(_) => "",
    }
}

/// How to ask a CLI whether it's signed in, and how to sign in (`signin.rs`) — for the CLIs
/// that have commands for it (checked on this machine: Claude Code 2.1, Codex 0.172).
pub struct Auth {
    /// Prints the state; exits 0 when signed in, 1 when not.
    pub status: &'static [&'static str],
    /// Signs in interactively (in a terminal; it may open the browser).
    pub login: &'static [&'static str],
}

pub fn auth(k: AgentKind) -> Option<Auth> {
    match k {
        // `claude auth status --json` → {"loggedIn": true, "email": …, "orgName": …,
        // "subscriptionType": "team"}
        AgentKind::Claude => Some(Auth {
            status: &["auth", "status", "--json"],
            login: &["auth", "login"],
        }),
        // `codex login status` → "Logged in using ChatGPT" / "Not logged in" (exit 1)
        AgentKind::Codex => Some(Auth {
            status: &["login", "status"],
            login: &["login"],
        }),
        _ => None,
    }
}

/// What a CLI's status command said: `Some(who)` = signed in ("n@x.com · Team", may be
/// empty), `None` = not signed in. An answer it can't read → `Err`.
pub fn parse_auth(k: AgentKind, code: Option<i32>, out: &str) -> Result<Option<String>, String> {
    let text = out.trim();
    if k == AgentKind::Claude {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            if v["loggedIn"].as_bool() != Some(true) {
                return Ok(None);
            }
            let mut who: Vec<String> = Vec::new();
            for key in ["email", "orgName"] {
                if let Some(x) = s(&v, key) {
                    if !who.contains(&x) {
                        who.push(x);
                    }
                }
            }
            if let Some(plan) = s(&v, "subscriptionType") {
                let mut c = plan.chars();
                who.push(
                    c.next()
                        .map(|f| f.to_uppercase().chain(c).collect())
                        .unwrap_or_default(),
                );
            }
            return Ok(Some(who.join(" · ")));
        }
    }
    let lower = text.to_lowercase();
    if lower.contains("not logged in") || lower.contains("not signed in") {
        return Ok(None);
    }
    match code {
        // "Logged in using ChatGPT" → "ChatGPT"
        Some(0) => Ok(Some(
            first_line(text, 80)
                .trim_start_matches("Logged in using ")
                .trim_start_matches("Logged in as ")
                .to_string(),
        )),
        Some(1) if !text.is_empty() => Ok(None),
        _ => Err(if text.is_empty() {
            format!("{} didn't say", name(k))
        } else {
            first_line(text, 120)
        }),
    }
}

/// Slash commands only the agent's own full-screen interface has — the headless run answers
/// "/x isn't available in this environment." (Claude Code 2.1, checked one by one), so
/// FoxLayers opens that interface with the command instead. Others are found when the agent
/// says so (`signin::terminal_only`).
pub fn terminal_commands(k: AgentKind) -> &'static [&'static str] {
    match k {
        AgentKind::Claude => &[
            "status",
            "help",
            "memory",
            "permissions",
            "hooks",
            "resume",
            "export",
            "terminal-setup",
            "ide",
            "plugin",
            "release-notes",
            "upgrade",
            "privacy-settings",
            "add-dir",
            "vim",
            "bug",
            "logout",
        ],
        _ => &[],
    }
}

/// The variable a CLI reads its config folder from (profiles); "" = none.
pub fn config_env(k: AgentKind) -> &'static str {
    match k {
        AgentKind::Claude => "CLAUDE_CONFIG_DIR",
        AgentKind::Codex => "CODEX_HOME",
        AgentKind::Hermes => "HERMES_HOME",
        AgentKind::Gemini => "GEMINI_CLI_HOME",
        AgentKind::Cursor => "CURSOR_CONFIG_DIR",
        AgentKind::OpenCode => "OPENCODE_CONFIG_DIR",
        AgentKind::Copilot => "COPILOT_HOME",
        AgentKind::Amp | AgentKind::Aider | AgentKind::Custom(_) => "",
    }
}

/// What "Let it run commands" means for this agent: (text, is it a warning).
pub fn run_note(k: AgentKind) -> (&'static str, bool) {
    match k {
        AgentKind::Claude => ("Claude Code's auto mode approves safe commands itself and refuses risky ones.", false),
        AgentKind::Codex => ("Codex runs commands in its sandbox, limited to the agent's copy of the repository.", false),
        AgentKind::Hermes => ("Hermes will run every command without asking (--yolo). Its own copy keeps your folder safe, but commands can still reach the rest of the computer.", true),
        AgentKind::Gemini => ("Gemini CLI runs every tool without asking (--approval-mode yolo); without it, only edits are approved.", true),
        AgentKind::Cursor => ("Cursor CLI needs --force to apply edits at all, which also lets it run commands unless your Cursor config denies them.", true),
        AgentKind::OpenCode => ("OpenCode approves every permission request (--auto); without it, a headless run refuses anything its config doesn't allow.", true),
        AgentKind::Copilot => ("Copilot CLI may use every tool (--allow-all-tools); without it, only file writes are allowed.", true),
        AgentKind::Amp => ("Amp runs tools without asking (--dangerously-allow-all).", true),
        AgentKind::Aider => ("Aider says yes to everything it asks (--yes-always), including running commands it suggests.", true),
        AgentKind::Custom(_) => ("A custom agent runs exactly the command you set up in Settings.", false),
    }
}

/// Text output (no JSON events): every line goes into the chat as the agent's words.
pub(super) fn is_text(k: AgentKind) -> bool {
    match k {
        AgentKind::Aider => true,
        AgentKind::Custom(id) => {
            super::custom::get(id).is_some_and(|c| c.format == super::custom::Format::Text)
        }
        _ => false,
    }
}

/// The effort levels an agent takes (Claude Code `--effort`, Codex `model_reasoning_effort`);
/// empty = it has none.
pub fn efforts(k: AgentKind) -> &'static [&'static str] {
    match k {
        AgentKind::Claude => &["low", "medium", "high", "xhigh", "max"],
        AgentKind::Codex => &["low", "medium", "high"],
        _ => &[],
    }
}

pub(super) fn can_resume(k: AgentKind) -> bool {
    match k {
        AgentKind::Aider => false,
        AgentKind::Custom(id) => {
            super::custom::get(id).is_some_and(|c| c.chat.contains("{session}"))
        }
        _ => true,
    }
}

/// The headless command of the newer CLIs (Claude, Codex and Hermes are in agents.rs).
/// `prompt` already carries the plan-mode preamble.
pub(super) fn command(
    k: AgentKind,
    exe: &Path,
    prompt: &str,
    cwd: &Path,
    resume: Option<&str>,
    o: &RunOpts,
) -> (Command, Option<String>) {
    let mut c = Command::new(exe);
    let images = super::attach::images_in(prompt, cwd);
    match k {
        AgentKind::Gemini => {
            c.args(["-o", "stream-json", "--approval-mode"]);
            c.arg(if o.run_commands && !o.plan {
                "yolo"
            } else {
                "auto_edit"
            });
            // a new worktree isn't a trusted folder yet
            c.env("GEMINI_CLI_TRUST_WORKSPACE", "true");
            if !o.model.is_empty() {
                c.args(["-m", &o.model]);
            }
            if let Some(s) = resume {
                c.args(["-r", s]);
            }
            // images are read from @path mentions in the prompt
            c.arg("-p").arg(prompt);
            (c, None)
        }
        AgentKind::Cursor => {
            c.args(["-p", "--output-format", "stream-json", "--trust"]);
            c.arg("--workspace").arg(cwd);
            if o.plan {
                c.args(["--mode", "plan"]);
            } else {
                c.arg("--force");
            }
            if !o.model.is_empty() {
                c.args(["--model", &o.model]);
            }
            if let Some(s) = resume {
                c.args(["--resume", s]);
            }
            c.arg(prompt);
            (c, None)
        }
        AgentKind::OpenCode => {
            c.args(["run", "--format", "json"]);
            if !o.model.is_empty() {
                c.args(["-m", &o.model]);
            }
            if let Some(s) = resume {
                c.args(["-s", s]);
            }
            if o.plan {
                c.args(["--agent", "plan"]);
            } else if o.run_commands {
                c.arg("--auto");
            }
            for img in &images {
                c.arg("-f").arg(img);
            }
            c.arg(prompt);
            (c, None)
        }
        AgentKind::Copilot => {
            c.arg("-p").arg(prompt);
            c.args(["--output-format=json", "--no-ask-user"]);
            if !o.model.is_empty() {
                c.arg(format!("--model={}", o.model));
            }
            if let Some(s) = resume {
                c.arg(format!("--resume={s}"));
            }
            if o.plan {
                c.arg("--plan");
            } else if o.run_commands {
                c.arg("--allow-all-tools");
            } else {
                c.arg("--allow-tool=write");
            }
            for img in &images {
                c.arg("--attachment").arg(img);
            }
            (c, None)
        }
        AgentKind::Amp => {
            if let Some(s) = resume {
                c.args(["threads", "continue", s]);
            }
            c.args(["--execute", "--stream-json"]);
            if !o.model.is_empty() {
                c.args(["--model", &o.model]);
            }
            if o.run_commands && !o.plan {
                c.arg("--dangerously-allow-all");
            }
            // the prompt goes in on stdin (also for `threads continue`)
            (c, Some(prompt.to_string()))
        }
        AgentKind::Aider => {
            c.args([
                "--no-pretty",
                "--no-stream",
                "--yes-always",
                "--no-auto-commits",
                "--no-gitignore",
                "--no-check-update",
                "--no-analytics",
                "--restore-chat-history",
            ]);
            if !o.model.is_empty() {
                c.args(["--model", &o.model]);
            }
            if o.plan {
                c.args(["--chat-mode", "ask"]);
            }
            c.arg("--message").arg(prompt);
            // images (and files) to look at go on the command line
            for img in &images {
                c.arg(img);
            }
            (c, None)
        }
        AgentKind::Custom(id) => match super::custom::get(id) {
            Some(cfg) => cfg.command(exe, prompt, cwd, resume, o),
            None => (c, Some(prompt.to_string())),
        },
        // the first three are built in agents.rs
        AgentKind::Claude | AgentKind::Codex | AgentKind::Hermes => (c, Some(prompt.to_string())),
    }
}

/// The agent's own interface in a terminal. `q` = the quoted program, `first` = the quoted
/// first message (plan preamble included).
pub(super) fn interactive(
    k: AgentKind,
    q: &str,
    resume: Option<&str>,
    first: Option<&str>,
    o: &RunOpts,
) -> String {
    let quote = super::shell_quote;
    let mut c = q.to_string();
    let model = (!o.model.is_empty()).then(|| quote(&o.model));
    match k {
        AgentKind::Gemini => {
            if let Some(m) = model {
                c.push_str(&format!(" -m {m}"));
            }
            if o.plan {
                c.push_str(" --approval-mode plan");
            }
            if let Some(s) = resume {
                c.push_str(&format!(" --resume {}", quote(s)));
            }
            if let Some(f) = first {
                c.push_str(&format!(" -i {f}"));
            }
        }
        AgentKind::Cursor => {
            if let Some(m) = model {
                c.push_str(&format!(" --model {m}"));
            }
            if o.plan {
                c.push_str(" --mode plan");
            }
            if let Some(s) = resume {
                c.push_str(&format!(" --resume {}", quote(s)));
            }
            if let Some(f) = first {
                c.push_str(&format!(" {f}"));
            }
        }
        AgentKind::OpenCode => {
            if let Some(m) = model {
                c.push_str(&format!(" -m {m}"));
            }
            if let Some(s) = resume {
                c.push_str(&format!(" -s {}", quote(s)));
            }
            if let Some(f) = first {
                c.push_str(&format!(" --prompt {f}"));
            }
        }
        AgentKind::Copilot => {
            if let Some(m) = model {
                c.push_str(&format!(" --model={m}"));
            }
            if o.plan {
                c.push_str(" --plan");
            }
            if let Some(s) = resume {
                c.push_str(&format!(" --resume={}", quote(s)));
            }
            if let Some(f) = first {
                c.push_str(&format!(" -i {f}"));
            }
        }
        AgentKind::Amp => {
            // no documented way to start the interface with a first message
            if let Some(s) = resume {
                c.push_str(&format!(" threads continue {}", quote(s)));
            }
            if let Some(m) = model {
                c.push_str(&format!(" --model {m}"));
            }
        }
        AgentKind::Aider => {
            c.push_str(" --no-auto-commits --no-gitignore --restore-chat-history");
            if let Some(m) = model {
                c.push_str(&format!(" --model {m}"));
            }
        }
        // custom agents (their own template) and the first three: agents.rs
        AgentKind::Custom(_) | AgentKind::Claude | AgentKind::Codex | AgentKind::Hermes => {}
    }
    c
}

/// Output line (already JSON) of a newer CLI → chat events.
pub(super) fn parse(k: AgentKind, v: &Value, cwd: &str) -> Vec<Ev> {
    match k {
        AgentKind::Gemini => parse_gemini(v, cwd),
        AgentKind::Cursor => parse_cursor(v, cwd),
        AgentKind::OpenCode => parse_opencode(v, cwd),
        AgentKind::Copilot => parse_copilot(v, cwd),
        AgentKind::Amp => parse_amp(v, cwd),
        AgentKind::Custom(id) => match super::custom::get(id).map(|c| c.format) {
            Some(super::custom::Format::Claude) => super::parse_claude(v, cwd),
            _ => super::parse_generic(v),
        },
        _ => super::parse_generic(v),
    }
}

/// "$ cmd", "Edit path", "Read path", "Grep pattern" … from a tool name and its arguments.
fn describe(name: &str, args: &Value, cwd: &str) -> String {
    let n = name.to_lowercase();
    let path = [
        "file_path",
        "filePath",
        "absolute_path",
        "path",
        "file",
        "target_file",
    ]
    .iter()
    .find_map(|k| s(args, k))
    .map(|p| short_path(&p, cwd));
    let get = |keys: &[&str]| keys.iter().find_map(|k| s(args, k));
    if n.contains("shell") || n.contains("bash") || n.contains("command") || n == "terminal" {
        if let Some(cmd) = get(&["command", "cmd"]) {
            return format!("$ {}", first_line(&cmd, 120));
        }
    }
    if n.contains("write")
        || n.contains("edit")
        || n.contains("replace")
        || n.contains("patch")
        || n.contains("create")
    {
        if let Some(p) = path {
            return format!("Edit {p}");
        }
    }
    if n.contains("read") || n == "view" || n == "cat" {
        if let Some(p) = path {
            return format!("Read {p}");
        }
    }
    if n.contains("grep") || n.contains("search_file") || n.contains("glob") || n == "find" {
        if let Some(q) = get(&["pattern", "query", "globPattern", "glob"]) {
            return format!("Search {}", first_line(&q, 80));
        }
    }
    if n.contains("fetch") || n.contains("web_page") {
        if let Some(u) = get(&["url"]) {
            return format!("Fetch {u}");
        }
    }
    if n.contains("search") {
        if let Some(q) = get(&["query"]) {
            return format!("Search \u{201C}{}\u{201D}", first_line(&q, 80));
        }
    }
    if n.contains("todo") {
        return "Update the plan".into();
    }
    match path.or_else(|| get(&["command", "pattern", "query", "url"])) {
        Some(a) => format!("{name}: {}", first_line(&a, 120)),
        None => name.to_string(),
    }
}

fn parse_gemini(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    match v["type"].as_str().unwrap_or("") {
        "init" => out.extend(s(v, "session_id").map(Ev::Session)),
        "message" if v["role"] == "assistant" => {
            let text = v["content"].as_str().unwrap_or("");
            if v["delta"] == true {
                if !text.is_empty() {
                    out.push(Ev::SayDelta(text.to_string()));
                }
            } else if let Some(t) = s(v, "content") {
                out.push(Ev::Say(t));
            }
        }
        "tool_use" => out.push(Ev::Act(describe(
            v["tool_name"].as_str().unwrap_or("tool"),
            &v["parameters"],
            cwd,
        ))),
        "tool_result" if v["status"] == "error" => {
            let msg = s(&v["error"], "message")
                .or_else(|| s(v, "output"))
                .unwrap_or_default();
            out.push(Ev::Note(format!("Tool error: {}", first_line(&msg, 160))));
        }
        "error" => {
            let msg = s(v, "message").unwrap_or_else(|| v.to_string());
            out.push(if v["severity"] == "warning" {
                Ev::Note(msg)
            } else {
                Ev::Fail(msg)
            });
        }
        "result" => {
            let st = &v["stats"];
            if st.is_object() {
                let n = |k: &str| st[k].as_u64().unwrap_or(0);
                let cached = n("cached");
                let input = st["input"]
                    .as_u64()
                    .unwrap_or_else(|| n("input_tokens").saturating_sub(cached));
                let model = st["models"]
                    .as_object()
                    .and_then(|m| m.keys().next().cloned())
                    .unwrap_or_default();
                out.push(Ev::Usage(crate::usage::Turn {
                    model,
                    tokens: crate::usage::Tokens {
                        input,
                        output: n("output_tokens"),
                        cache_read: cached,
                        cache_write: 0,
                    },
                    cost: None,
                }));
            }
            let ok = v["status"].as_str().unwrap_or("success") == "success";
            out.push(Ev::Result {
                ok,
                text: if ok { None } else { s(&v["error"], "message") },
                cost: None,
            });
        }
        _ => {}
    }
    out
}

fn parse_cursor(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    match v["type"].as_str().unwrap_or("") {
        "system" if v["subtype"] == "init" => out.extend(s(v, "session_id").map(Ev::Session)),
        "assistant" => {
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                if b["type"] == "text" {
                    out.extend(s(b, "text").map(Ev::Say));
                }
            }
        }
        "tool_call" => {
            let call = &v["tool_call"];
            let (key, body) = call
                .as_object()
                .and_then(|m| m.iter().next())
                .map(|(k, b)| (k.clone(), b.clone()))
                .unwrap_or_default();
            if v["subtype"] == "started" {
                let label = if key == "function" {
                    let args = body["arguments"]
                        .as_str()
                        .and_then(|a| serde_json::from_str::<Value>(a).ok())
                        .unwrap_or_default();
                    describe(body["name"].as_str().unwrap_or("tool"), &args, cwd)
                } else {
                    let name = key.trim_end_matches("ToolCall");
                    describe(name, &body["args"], cwd)
                };
                out.push(Ev::Act(label));
            } else if v["subtype"] == "completed" {
                let r = &body["result"];
                if let Some(e) = r.get("error").or_else(|| r.get("failure")) {
                    let msg = s(e, "message")
                        .or_else(|| e.as_str().map(String::from))
                        .unwrap_or_else(|| e.to_string());
                    out.push(Ev::Note(format!("Tool error: {}", first_line(&msg, 160))));
                }
            }
        }
        "result" => {
            out.extend(s(v, "session_id").map(Ev::Session));
            let u = &v["usage"];
            if u.is_object() {
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                out.push(Ev::Usage(crate::usage::Turn {
                    model: String::new(),
                    tokens: crate::usage::Tokens {
                        input: n("inputTokens"),
                        output: n("outputTokens"),
                        cache_read: n("cacheReadTokens"),
                        cache_write: n("cacheWriteTokens"),
                    },
                    cost: None,
                }));
            }
            let ok =
                v["is_error"] != true && v["subtype"].as_str().unwrap_or("success") == "success";
            // the result repeats every message of the turn joined together: not shown again
            out.push(Ev::Result {
                ok,
                text: if ok {
                    None
                } else {
                    s(v, "result").or_else(|| s(v, "error"))
                },
                cost: None,
            });
        }
        _ => {}
    }
    out
}

fn parse_opencode(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    let part = &v["part"];
    match v["type"].as_str().unwrap_or("") {
        "step_start" => out.extend(s(v, "sessionID").map(Ev::Session)),
        "text" => out.extend(s(part, "text").map(Ev::Say)),
        "tool_use" => {
            let st = &part["state"];
            out.push(Ev::Act(describe(
                part["tool"].as_str().unwrap_or("tool"),
                &st["input"],
                cwd,
            )));
            if st["status"] == "error" {
                let msg = s(st, "error").unwrap_or_default();
                out.push(Ev::Note(format!("Tool error: {}", first_line(&msg, 160))));
            }
        }
        "step_finish" => {
            let t = &part["tokens"];
            if t.is_object() {
                let n = |x: &Value| x.as_u64().unwrap_or(0);
                out.push(Ev::Usage(crate::usage::Turn {
                    model: String::new(),
                    tokens: crate::usage::Tokens {
                        input: n(&t["input"]),
                        output: n(&t["output"]) + n(&t["reasoning"]),
                        cache_read: n(&t["cache"]["read"]),
                        cache_write: n(&t["cache"]["write"]),
                    },
                    cost: part["cost"].as_f64().filter(|c| *c > 0.0),
                }));
            }
        }
        "error" => {
            out.extend(s(v, "sessionID").map(Ev::Session));
            out.push(Ev::Fail(
                s(&v["error"], "message").unwrap_or_else(|| v["error"].to_string()),
            ));
        }
        "retry" => out.push(Ev::Note(format!(
            "Retrying (attempt {})…",
            v["attempt"].as_u64().unwrap_or(1)
        ))),
        _ => {}
    }
    out
}

fn parse_copilot(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = Vec::new();
    let d = &v["data"];
    match v["type"].as_str().unwrap_or("") {
        "session.start" => out.extend(s(d, "sessionId").map(Ev::Session)),
        "assistant.message" => out.extend(s(d, "content").map(Ev::Say)),
        "tool.execution_start" => out.push(Ev::Act(describe(
            d["toolName"].as_str().unwrap_or("tool"),
            &d["arguments"],
            cwd,
        ))),
        "tool.execution_complete" if d["success"] == false => {
            let msg = s(&d["error"], "message")
                .or_else(|| s(d, "error"))
                .unwrap_or_default();
            out.push(Ev::Note(format!("Tool error: {}", first_line(&msg, 160))));
        }
        "session.error" => out.push(Ev::Fail(
            s(d, "message").unwrap_or_else(|| "Copilot reported an error".into()),
        )),
        "result" => {
            out.extend(s(v, "sessionId").map(Ev::Session));
            let ok = v["exitCode"].as_i64().unwrap_or(0) == 0;
            if let Some(n) = v["usage"]["premiumRequests"].as_f64().filter(|n| *n > 0.0) {
                out.push(Ev::Note(format!("{n} premium request(s)")));
            }
            out.push(Ev::Result {
                ok,
                text: None,
                cost: None,
            });
        }
        _ => {}
    }
    out
}

/// Amp's stream-json is Claude Code's format; usage comes per assistant message.
fn parse_amp(v: &Value, cwd: &str) -> Vec<Ev> {
    let mut out = super::parse_claude(v, cwd);
    match v["type"].as_str().unwrap_or("") {
        "assistant" => {
            let u = &v["message"]["usage"];
            if u.is_object() {
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                out.push(Ev::Usage(crate::usage::Turn {
                    model: s(&v["message"], "model").unwrap_or_default(),
                    tokens: crate::usage::Tokens {
                        input: n("input_tokens"),
                        output: n("output_tokens"),
                        cache_read: n("cache_read_input_tokens"),
                        cache_write: n("cache_creation_input_tokens"),
                    },
                    cost: None,
                }));
            }
        }
        "result" if v["is_error"] == true => {
            if let (Some(e), Some(Ev::Result { text, .. })) = (s(v, "error"), out.last_mut()) {
                if text.is_none() {
                    *text = Some(e);
                }
            }
        }
        "system" if v["error"].is_string() => {
            out.extend(s(v, "error").map(Ev::Fail));
        }
        _ => {}
    }
    out
}

// ---------------------------------------------------------------------------
// Picking an agent
// ---------------------------------------------------------------------------

/// "X isn't installed" with its one-line install command (copy) and the install page.
pub(super) fn install_note(ui: &mut egui::Ui, k: AgentKind) {
    let p = pal(ui);
    ui.horizontal_wrapped(|ui| {
        if let AgentKind::Custom(_) = k {
            ui.label(
                RichText::new(format!(
                    "{}'s program isn't on your PATH — check its command in Settings → Custom agents.",
                    k.name()
                ))
                .color(p.yellow),
            );
            return;
        }
        ui.label(RichText::new(format!("{} isn't installed (or not on your PATH).", k.name())).color(p.yellow));
        let hint = install_hint(k);
        if !hint.is_empty()
            && ui
                .add(egui::Button::new(RichText::new(hint).monospace().small()))
                .on_hover_text("Copy — run it in a terminal, then come back")
                .clicked()
        {
            ui.ctx().copy_text(hint.to_string());
        }
        if ui.link("How to install").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(k.install_url()));
        }
    });
}

/// New chat: the agents that aren't installed, with how to install them.
pub(super) fn missing_menu(
    ui: &mut egui::Ui,
    installed: &[(AgentKind, Option<std::path::PathBuf>)],
) {
    let missing: Vec<AgentKind> = installed
        .iter()
        .filter(|(_, p)| p.is_none())
        .map(|(k, _)| *k)
        .collect();
    if missing.is_empty() {
        return;
    }
    ui.menu_button(
        RichText::new(format!("More agents ({})", missing.len())).small(),
        |ui| {
            ui.set_min_width(330.0);
            ui.label(
                RichText::new("Not installed — click to copy the install command")
                    .small()
                    .weak(),
            );
            for k in missing {
                let hint = install_hint(k);
                let r = ui
                    .button(format!(
                        "{}   {}",
                        k.name(),
                        if hint.is_empty() {
                            "(check its command in Settings)"
                        } else {
                            hint
                        }
                    ))
                    .on_hover_text(k.install_url());
                if r.clicked() {
                    if !hint.is_empty() {
                        ui.ctx().copy_text(hint.to_string());
                    }
                    ui.close();
                }
            }
        },
    );
}

/// The intro page's agent cards: installed first, in centred rows.
pub(super) fn agent_cards(ui: &mut egui::Ui, installed: &[(AgentKind, bool)]) {
    let p = pal(ui);
    let mut list = installed.to_vec();
    list.sort_by_key(|(_, ok)| !*ok);
    let card_w = 150.0;
    let per_row = ((ui.available_width() / card_w).floor() as usize).clamp(1, 5);
    for row in list.chunks(per_row) {
        ui.horizontal(|ui| {
            let w = row.len() as f32 * card_w;
            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
            for (k, ok) in row {
                egui::Frame::new()
                    .fill(p.surface0)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(118.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(k.name()).strong().color(p.text_strong));
                            if *ok {
                                ui.label(RichText::new("✔ installed").small().color(p.green));
                            } else if ui
                                .link(RichText::new("Install").small())
                                .on_hover_text(install_hint(*k))
                                .clicked()
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(k.install_url()));
                            }
                        });
                    });
            }
        });
        ui.add_space(6.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(k: AgentKind, line: &str) -> Vec<Ev> {
        super::super::parse_line(k, line, Path::new("/w"))
    }

    fn args(c: &Command) -> String {
        c.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Sample lines from the Gemini CLI source (nonInteractiveCli.test.ts.snap) — from docs,
    /// untested locally (gemini isn't installed here).
    #[test]
    fn gemini_stream_json() {
        let g = AgentKind::Gemini;
        assert_eq!(
            p(
                g,
                r#"{"type":"init","timestamp":"t","session_id":"test-session-id","model":"test-model"}"#
            ),
            vec![Ev::Session("test-session-id".into())]
        );
        assert_eq!(
            p(
                g,
                r#"{"type":"message","timestamp":"t","role":"assistant","content":"Thinking...","delta":true}"#
            ),
            vec![Ev::SayDelta("Thinking...".into())]
        );
        assert!(p(g, r#"{"type":"message","role":"user","content":"hi"}"#).is_empty());
        assert_eq!(
            p(
                g,
                r#"{"type":"tool_use","timestamp":"t","tool_name":"run_shell_command","tool_id":"tool-1","parameters":{"command":"npm test"}}"#
            ),
            vec![Ev::Act("$ npm test".into())]
        );
        assert_eq!(
            p(
                g,
                r#"{"type":"tool_use","tool_name":"replace","tool_id":"t2","parameters":{"file_path":"/w/src/a.ts"}}"#
            ),
            vec![Ev::Act("Edit src/a.ts".into())]
        );
        assert_eq!(
            p(
                g,
                r#"{"type":"error","timestamp":"t","severity":"warning","message":"Loop detected, stopping execution"}"#
            ),
            vec![Ev::Note("Loop detected, stopping execution".into())]
        );
        let r = p(
            g,
            r#"{"type":"result","timestamp":"t","status":"success","stats":{"total_tokens":130,"input_tokens":100,"output_tokens":30,"cached":60,"input":40,"duration_ms":5,"tool_calls":0,"models":{"gemini-3-pro":{}}}}"#,
        );
        assert_eq!(r.len(), 2);
        match &r[0] {
            Ev::Usage(t) => {
                assert_eq!(t.model, "gemini-3-pro");
                assert_eq!(
                    (t.tokens.input, t.tokens.cache_read, t.tokens.output),
                    (40, 60, 30)
                );
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(
            r[1],
            Ev::Result {
                ok: true,
                text: None,
                cost: None
            }
        );
    }

    /// Sample lines from Cursor's output-format docs (archived Jul 2026) — untested locally.
    #[test]
    fn cursor_stream_json() {
        let c = AgentKind::Cursor;
        assert_eq!(
            p(
                c,
                r#"{"type":"system","subtype":"init","apiKeySource":"login","cwd":"/w","session_id":"c6b62c6f","model":"Claude 4 Sonnet","permissionMode":"default"}"#
            ),
            vec![Ev::Session("c6b62c6f".into())]
        );
        assert_eq!(
            p(
                c,
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"I'll read the README.md file"}]},"session_id":"c6b62c6f"}"#
            ),
            vec![Ev::Say("I'll read the README.md file".into())]
        );
        assert_eq!(
            p(
                c,
                r#"{"type":"tool_call","subtype":"started","call_id":"toolu_1","tool_call":{"readToolCall":{"args":{"path":"README.md"}}},"session_id":"c6b62c6f"}"#
            ),
            vec![Ev::Act("Read README.md".into())]
        );
        assert_eq!(
            p(
                c,
                r#"{"type":"tool_call","subtype":"started","call_id":"t2","tool_call":{"shellToolCall":{"args":{"command":"npm test"}}}}"#
            ),
            vec![Ev::Act("$ npm test".into())]
        );
        assert!(p(c, r#"{"type":"tool_call","subtype":"completed","call_id":"toolu_1","tool_call":{"readToolCall":{"args":{"path":"README.md"},"result":{"success":{"content":"Project","totalLines":54}}}}}"#).is_empty());
        assert_eq!(
            p(
                c,
                r#"{"type":"result","subtype":"success","duration_ms":5234,"is_error":false,"result":"I'll read the README.md fileDone!","session_id":"c6b62c6f","request_id":"10e1"}"#
            ),
            vec![
                Ev::Session("c6b62c6f".into()),
                Ev::Result {
                    ok: true,
                    text: None,
                    cost: None
                }
            ]
        );
    }

    /// Lines built from OpenCode v2's `emit()` (packages/cli/src/run/noninteractive.ts) —
    /// untested locally.
    #[test]
    fn opencode_json() {
        let o = AgentKind::OpenCode;
        assert_eq!(
            p(
                o,
                r#"{"type":"step_start","timestamp":1,"sessionID":"ses_1","part":{"id":"prt_1","sessionID":"ses_1","messageID":"msg_1","type":"step-start","snapshot":"x"}}"#
            ),
            vec![Ev::Session("ses_1".into())]
        );
        assert_eq!(
            p(
                o,
                r#"{"type":"text","timestamp":2,"sessionID":"ses_1","part":{"id":"prt_2","type":"text","text":"Found it.","time":{"start":1,"end":2}}}"#
            ),
            vec![Ev::Say("Found it.".into())]
        );
        assert_eq!(
            p(
                o,
                r#"{"type":"tool_use","timestamp":3,"sessionID":"ses_1","part":{"type":"tool","id":"call_1","tool":"grep","state":{"status":"completed","input":{"pattern":"TODO"},"output":"Found 2 matches","title":"grep"}}}"#
            ),
            vec![Ev::Act("Search TODO".into())]
        );
        assert_eq!(
            p(
                o,
                r#"{"type":"tool_use","sessionID":"ses_1","part":{"type":"tool","tool":"bash","state":{"status":"error","input":{"command":"make"},"error":"exit 2"}}}"#
            ),
            vec![
                Ev::Act("$ make".into()),
                Ev::Note("Tool error: exit 2".into())
            ]
        );
        match &p(
            o,
            r#"{"type":"step_finish","timestamp":4,"sessionID":"ses_1","part":{"type":"step-finish","reason":"stop","cost":0.25,"tokens":{"input":3,"output":5,"reasoning":7,"cache":{"read":11,"write":13}}}}"#,
        )[..]
        {
            [Ev::Usage(t)] => {
                assert_eq!(t.cost, Some(0.25));
                assert_eq!(
                    (
                        t.tokens.input,
                        t.tokens.output,
                        t.tokens.cache_read,
                        t.tokens.cache_write
                    ),
                    (3, 12, 11, 13)
                );
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(
            p(
                o,
                r#"{"type":"error","timestamp":5,"sessionID":"ses_1","error":{"type":"unknown","message":"No provider"}}"#
            ),
            vec![Ev::Session("ses_1".into()), Ev::Fail("No provider".into())]
        );
    }

    /// Copilot CLI JSONL (shapes from the Copilot SDK schema and a third-party capture) —
    /// untested locally.
    #[test]
    fn copilot_json() {
        let c = AgentKind::Copilot;
        assert_eq!(
            p(
                c,
                r#"{"type":"session.start","data":{"sessionId":"efc9"},"id":"1","timestamp":"t"}"#
            ),
            vec![Ev::Session("efc9".into())]
        );
        assert_eq!(
            p(
                c,
                r#"{"type":"assistant.message","data":{"messageId":"c4","content":"hello","toolRequests":[],"phase":"final_answer","outputTokens":31},"id":"f6","timestamp":"t"}"#
            ),
            vec![Ev::Say("hello".into())]
        );
        assert_eq!(
            p(
                c,
                r#"{"type":"tool.execution_start","data":{"toolName":"shell","toolCallId":"call-1","arguments":{"command":"ls"}}}"#
            ),
            vec![Ev::Act("$ ls".into())]
        );
        assert!(p(
            c,
            r#"{"type":"assistant.turn_start","data":{"turnId":"0"}}"#
        )
        .is_empty());
        assert_eq!(
            p(
                c,
                r#"{"type":"result","timestamp":"t","sessionId":"efc9f463","exitCode":0,"usage":{"premiumRequests":1,"totalApiDurationMs":6046}}"#
            ),
            vec![
                Ev::Session("efc9f463".into()),
                Ev::Note("1 premium request(s)".into()),
                Ev::Result {
                    ok: true,
                    text: None,
                    cost: None
                }
            ]
        );
    }

    /// Amp's documented stream-json samples (ampcode.com manual) — untested locally.
    #[test]
    fn amp_stream_json() {
        let a = AgentKind::Amp;
        assert_eq!(
            p(
                a,
                r#"{"type":"system","subtype":"init","cwd":"/w","session_id":"T-f994","tools":["Bash"],"mcp_servers":[]}"#
            ),
            vec![Ev::Session("T-f994".into())]
        );
        let evs = p(
            a,
            r#"{"type":"assistant","message":{"type":"message","role":"assistant","content":[{"type":"text","text":"8"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"cache_creation_input_tokens":16256,"cache_read_input_tokens":0,"output_tokens":99,"max_tokens":968000}},"parent_tool_use_id":null,"session_id":"T-f994"}"#,
        );
        assert_eq!(evs[0], Ev::Say("8".into()));
        assert!(evs.iter().any(
            |e| matches!(e, Ev::Usage(t) if t.tokens.output == 99 && t.tokens.cache_write == 16256)
        ));
        assert!(evs.contains(&Ev::Context(16266)), "the context it read");
        let r = p(
            a,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"error":"tool needs approval","duration_ms":1,"num_turns":1,"session_id":"T-f994"}"#,
        );
        assert_eq!(
            r.last(),
            Some(&Ev::Result {
                ok: false,
                text: Some("tool needs approval".into()),
                cost: None
            })
        );
    }

    #[test]
    fn aider_is_plain_text() {
        assert_eq!(
            p(AgentKind::Aider, "Applied edit to src/a.py"),
            vec![Ev::SayDelta("Applied edit to src/a.py\n".into())]
        );
        assert_eq!(p(AgentKind::Aider, ""), vec![Ev::SayDelta("\n".into())]);
    }

    #[test]
    fn headless_commands() {
        let o = RunOpts {
            run_commands: true,
            model: "pro".into(),
            plan: false,
            ..Default::default()
        };
        let cwd = Path::new("/w");
        let cmd = |k: AgentKind, o: &RunOpts, resume: Option<&str>| {
            let (c, stdin) = command(k, Path::new("x"), "fix it", cwd, resume, o);
            (args(&c), stdin)
        };
        let (a, stdin) = cmd(AgentKind::Gemini, &o, Some("s1"));
        assert_eq!(
            a,
            "-o stream-json --approval-mode yolo -m pro -r s1 -p fix it"
        );
        assert!(stdin.is_none());
        let plan = RunOpts {
            plan: true,
            ..o.clone()
        };
        assert!(cmd(AgentKind::Gemini, &plan, None).0.contains("auto_edit"));
        assert_eq!(
            cmd(AgentKind::Cursor, &o, Some("c1")).0,
            "-p --output-format stream-json --trust --workspace /w --force --model pro --resume c1 fix it"
        );
        assert!(cmd(AgentKind::Cursor, &plan, None)
            .0
            .contains("--mode plan"));
        assert_eq!(
            cmd(AgentKind::OpenCode, &o, Some("ses_1")).0,
            "run --format json -m pro -s ses_1 --auto fix it"
        );
        assert_eq!(
            cmd(AgentKind::Copilot, &o, Some("id1")).0,
            "-p fix it --output-format=json --no-ask-user --model=pro --resume=id1 --allow-all-tools"
        );
        let edits = RunOpts {
            run_commands: false,
            ..o.clone()
        };
        assert!(cmd(AgentKind::Copilot, &edits, None)
            .0
            .ends_with("--allow-tool=write"));
        let (a, stdin) = cmd(AgentKind::Amp, &o, Some("T-1"));
        assert_eq!(
            a,
            "threads continue T-1 --execute --stream-json --model pro --dangerously-allow-all"
        );
        assert_eq!(stdin.as_deref(), Some("fix it"));
        assert!(cmd(AgentKind::Aider, &plan, None)
            .0
            .contains("--chat-mode ask --message fix it"));
    }

    #[test]
    fn interactive_lines() {
        let d = RunOpts::default();
        let o = RunOpts {
            model: "flash".into(),
            plan: true,
            run_commands: false,
            ..Default::default()
        };
        assert_eq!(
            interactive(AgentKind::Gemini, "gemini", Some("s1"), Some("'go on'"), &o),
            "gemini -m flash --approval-mode plan --resume s1 -i 'go on'"
        );
        assert_eq!(
            interactive(AgentKind::Copilot, "copilot", None, Some("hi"), &d),
            "copilot -i hi"
        );
        assert_eq!(
            interactive(
                AgentKind::OpenCode,
                "opencode",
                Some("ses_1"),
                Some("hi"),
                &d
            ),
            "opencode -s ses_1 --prompt hi"
        );
        assert_eq!(
            interactive(AgentKind::Amp, "amp", Some("T-1"), Some("ignored"), &d),
            "amp threads continue T-1"
        );
        assert_eq!(
            interactive(AgentKind::Cursor, "cursor-agent", None, Some("hi"), &d),
            "cursor-agent hi"
        );
    }

    /// The whole pipeline with stand-in CLIs (never a real agent): a Gemini-style stream with
    /// a pasted image in the prompt, then a plain-text custom agent.
    #[test]
    #[cfg(unix)]
    fn fake_new_agents_run_in_their_worktrees() {
        use super::super::{Agents, NewTask, Role, StartMode, Status};
        use std::collections::HashMap;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.com"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ] {
            let out = crate::git::run_git(
                r,
                &a.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        }
        let bin = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let p = bin.path().join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let gemini = script(
            "gemini",
            r#"#!/bin/sh
printf '%s\n' "$@" > args.txt
echo '{"type":"init","timestamp":"t","session_id":"g-1","model":"gemini-3-pro"}'
echo '{"type":"message","role":"assistant","content":"I can see ","delta":true}'
echo '{"type":"message","role":"assistant","content":"the red banner.","delta":true}'
echo '{"type":"tool_use","tool_name":"write_file","tool_id":"t1","parameters":{"file_path":"'"$PWD"'/fix.txt"}}'
echo fixed > fix.txt
echo '{"type":"result","status":"success","stats":{"input_tokens":100,"output_tokens":30,"cached":60,"input":40,"models":{"gemini-3-pro":{}}}}'
"#,
        );
        let ctx = eframe::egui::Context::default();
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
        let img = eframe::egui::ColorImage::new([1, 1], vec![eframe::egui::Color32::RED]);
        let m = super::super::attach::stage_image(&img).unwrap();
        let new = |kind: AgentKind, prompt: String| NewTask {
            here: false,
            repo: r.to_path_buf(),
            repo_name: "demo".into(),
            base: "main".into(),
            prompt,
            kind,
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
        };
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
        let id = agents.create(
            new(AgentKind::Gemini, format!("What's wrong? @{m}")),
            gemini,
        );
        wait(&mut agents);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        let log: Vec<&str> = t.log.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(t.status, Status::Idle, "{log:#?}");
        assert_eq!(t.session.as_deref(), Some("g-1"));
        assert!(t
            .log
            .iter()
            .any(|l| l.role == Role::Agent && l.text == "I can see the red banner."));
        assert!(log.contains(&"Edit fix.txt"), "{log:#?}");
        assert_eq!(t.x.tokens.output, 30);
        assert_eq!(t.x.tokens.cache_read, 60);
        // the pasted image was copied into the copy before the run, and is ignored by git
        assert!(t.worktree.join(&m).is_file());
        assert_eq!(t.changes.0, 2, "args.txt and fix.txt — not the attachment");
        let args = std::fs::read_to_string(t.worktree.join("args.txt")).unwrap();
        assert!(args.contains("--approval-mode\nyolo\n"), "{args}");
        assert!(args.contains(&format!("What's wrong? @{m}")), "{args}");

        // a plain-text custom agent: the prompt as an argument, its lines as the answer
        let mine = script(
            "mine",
            "#!/bin/sh\necho \"you said: $2\"\necho\necho 'bye'\n",
        );
        let _g = super::super::custom::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        super::super::custom::set(vec![super::super::custom::CustomAgent {
            id: 42,
            name: "Mine".into(),
            chat: format!("{} --say {{prompt}}", mine.display()),
            format: super::super::custom::Format::Text,
            ..Default::default()
        }]);
        let id = agents.create(new(AgentKind::Custom(42), "hello".into()), mine);
        wait(&mut agents);
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Idle);
        assert!(
            t.log
                .iter()
                .any(|l| l.role == Role::Agent && l.text == "you said: hello\n\nbye\n"),
            "{:#?}",
            t.log.iter().map(|l| &l.text).collect::<Vec<_>>()
        );
    }
}
