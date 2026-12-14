//! A real "Needs you": the agents tell FoxLayers themselves when they wait for you.
//!
//! - Claude Code gets an extra settings file (`claude --settings <file>`, which *adds* to the
//!   user's own settings — hooks from all sources run) with hooks for `UserPromptSubmit`
//!   (working), `PermissionRequest` / `Notification` (needs you) and `Stop` (done → review).
//! - Codex's interface gets `-c notify=[…]` (its turn-complete program); a `notify` the user
//!   already has in `config.toml` is chained, not lost.
//!
//! Each hook runs our own executable as `foxlayers --agent-hook` (handled in `main` before any
//! window opens, like the askpass helper): it reads the hook JSON (stdin for Claude, the last
//! argument for Codex) and hands it to the running app over a localhost socket guarded by a
//! random token. Port, token and chat id come from the agent's environment (`FOXGIT_HOOK_*`,
//! set for every process of a chat), so one settings file serves every chat.

use super::{AgentKind, Agents, Role, Status, Task};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const ENV_PORT: &str = "FOXGIT_HOOK_PORT";
const ENV_TOKEN: &str = "FOXGIT_HOOK_TOKEN";
const ENV_TASK: &str = "FOXGIT_HOOK_TASK";
const MAGIC: &str = "FOXGIT-HOOK1";
pub const FLAG: &str = "--agent-hook";

/// What an agent said about itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// It took a prompt and is working.
    Working,
    /// It waits for you: a permission, a question, idle at its prompt.
    NeedsInput(String),
    /// It finished its turn (its last words, when given).
    Done(Option<String>),
    /// Anything else (auth messages …).
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub task: u64,
    pub kind: Kind,
}

/// Where a chat stands according to its hooks.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Unknown,
    Working,
    NeedsInput(String),
    Done,
}

/// A hook's JSON (Claude Code hook input, or Codex's notify payload) → what it means.
pub fn parse_payload(json: &str) -> Kind {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json.trim()) else {
        return Kind::Other;
    };
    let text = |k: &str| {
        v[k].as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    // Codex: {"type":"agent-turn-complete", "last-assistant-message": …}
    if v["type"] == "agent-turn-complete" {
        return Kind::Done(text("last-assistant-message"));
    }
    match v["hook_event_name"].as_str().unwrap_or("") {
        "UserPromptSubmit" => Kind::Working,
        "PermissionRequest" => Kind::NeedsInput(match text("tool_name") {
            Some(t) => format!("Claude needs your permission to use {t}"),
            None => "Claude needs your permission".into(),
        }),
        "Notification" => match v["notification_type"].as_str().unwrap_or("") {
            "permission_prompt"
            | "idle_prompt"
            | "elicitation_dialog"
            | "elicitation_url_dialog"
            | "agent_needs_input" => Kind::NeedsInput(
                text("message").unwrap_or_else(|| "is waiting for your input".into()),
            ),
            // older versions send no type: go by the words
            "" => match text("message") {
                Some(m)
                    if ["permission", "waiting", "input", "approve"]
                        .iter()
                        .any(|w| m.to_lowercase().contains(w)) =>
                {
                    Kind::NeedsInput(m)
                }
                _ => Kind::Other,
            },
            _ => Kind::Other,
        },
        "Stop" => Kind::Done(text("last_assistant_message")),
        "StopFailure" => Kind::NeedsInput("Claude stopped with an error".into()),
        _ => Kind::Other,
    }
}

/// The extra Claude Code settings: our hook command on four events.
pub fn claude_settings(exe: &Path) -> String {
    let cmd = format!("{} {FLAG}", super::shell_quote(&exe.to_string_lossy()));
    let hook =
        serde_json::json!([{ "hooks": [{ "type": "command", "command": cmd, "timeout": 10 }] }]);
    serde_json::json!({
        "hooks": {
            "UserPromptSubmit": hook,
            "PermissionRequest": hook,
            "Notification": hook,
            "Stop": hook,
        }
    })
    .to_string()
}

/// `notify = [...]` of a Codex config.toml (top level only). `Err` = there is one but it
/// couldn't be read (then FoxLayers leaves Codex's notify alone).
pub fn parse_notify(toml: &str) -> Result<Option<Vec<String>>, ()> {
    for line in toml.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            break; // a table: the top level is over
        }
        let Some(rest) = l.strip_prefix("notify") else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.split(" #").next().unwrap_or("").trim();
        // TOML basic strings in an array read like JSON
        return serde_json::from_str::<Vec<String>>(value)
            .map(Some)
            .map_err(|_| ());
    }
    Ok(None)
}

/// `-c notify=[…]` for Codex's interface: our hook, then the user's own notify program.
pub fn codex_notify_arg(exe: &Path, user: &[String]) -> String {
    let mut argv = vec![exe.to_string_lossy().to_string(), FLAG.to_string()];
    if !user.is_empty() {
        argv.push("--".into());
        argv.extend(user.iter().cloned());
    }
    // a TOML array of basic strings, written the JSON way
    format!(
        "notify={}",
        serde_json::to_string(&argv).unwrap_or_else(|_| "[]".into())
    )
}

// ---------------------------------------------------------------------------
// The socket
// ---------------------------------------------------------------------------

struct Server {
    port: u16,
    token: String,
    exe: PathBuf,
    /// The Claude settings file (None if it couldn't be written).
    settings: Option<PathBuf>,
}

static SERVER: OnceLock<Server> = OnceLock::new();
static EVENTS: Mutex<Option<Receiver<Event>>> = Mutex::new(None);

fn token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut s = String::new();
    for i in 0..2u8 {
        let mut h = RandomState::new().build_hasher();
        h.write_u8(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

/// Accept hook messages on `listener`; good ones arrive on the returned channel.
fn serve(
    listener: TcpListener,
    token: String,
    wake: impl Fn() + Send + 'static,
) -> Receiver<Event> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            if let Some(ev) = read_one(conn, &token) {
                if tx.send(ev).is_err() {
                    break;
                }
                wake();
            }
        }
    });
    rx
}

fn read_one(mut conn: TcpStream, token: &str) -> Option<Event> {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let _ = (&mut conn).take(1 << 20).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut parts = text.splitn(3, '\n');
    if parts.next()? != format!("{MAGIC} {token}") {
        return None;
    }
    let task = parts.next()?.trim().parse().ok()?;
    let kind = parse_payload(parts.next().unwrap_or(""));
    Some(Event { task, kind })
}

/// Hand one hook message to the app.
fn deliver(port: u16, token: &str, task: u64, json: &str) -> std::io::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800))?;
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    s.write_all(format!("{MAGIC} {token}\n{task}\n{json}").as_bytes())?;
    s.shutdown(std::net::Shutdown::Write)
}

/// Start listening (once, at app start) and write the Claude settings file.
pub fn start(ctx: &eframe::egui::Context) {
    if SERVER.get().is_some() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return;
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else {
        return;
    };
    let tok = token();
    let settings = eframe::storage_dir(crate::DATA_DIR).and_then(|d| {
        let dir = d.join("hooks");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("claude-settings.json");
        write_private(&path, &claude_settings(&exe)).ok()?;
        Some(path)
    });
    let ctx = ctx.clone();
    let rx = serve(listener, tok.clone(), move || ctx.request_repaint());
    if let Ok(mut g) = EVENTS.lock() {
        *g = Some(rx);
    }
    let _ = SERVER.set(Server {
        port,
        token: tok,
        exe,
        settings,
    });
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

/// Variables for every process of chat `id` (empty until `start`, e.g. in tests).
pub fn env(id: u64) -> Vec<(String, String)> {
    let Some(s) = SERVER.get() else {
        return Vec::new();
    };
    vec![
        (ENV_PORT.into(), s.port.to_string()),
        (ENV_TOKEN.into(), s.token.clone()),
        (ENV_TASK.into(), id.to_string()),
    ]
}

/// `--settings <file>` for a Claude Code run of a chat with hooks on.
pub fn claude_args(envs: &[(String, String)]) -> Vec<String> {
    match SERVER.get().and_then(|s| s.settings.as_ref()) {
        Some(f) if envs.iter().any(|(k, _)| k == ENV_TASK) => {
            vec!["--settings".into(), f.display().to_string()]
        }
        _ => Vec::new(),
    }
}

/// The agent's terminal command with the hooks added after the program.
pub fn terminal_line(kind: AgentKind, line: &str, exe: &Path, envs: &[(String, String)]) -> String {
    let q = super::shell_quote(&exe.to_string_lossy());
    let Some(rest) = line.strip_prefix(&q) else {
        return line.to_string();
    };
    let extra = match kind {
        AgentKind::Claude => claude_args(envs)
            .iter()
            .map(|a| super::shell_quote(a))
            .collect::<Vec<_>>()
            .join(" "),
        AgentKind::Codex if envs.iter().any(|(k, _)| k == ENV_TASK) => {
            let home = envs
                .iter()
                .find(|(k, _)| k == "CODEX_HOME")
                .map(|(_, v)| PathBuf::from(v))
                .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")));
            let toml = home
                .map(|h| std::fs::read_to_string(h.join("config.toml")).unwrap_or_default())
                .unwrap_or_default();
            match (parse_notify(&toml), SERVER.get()) {
                (Ok(user), Some(s)) => format!(
                    "-c {}",
                    super::shell_quote(&codex_notify_arg(&s.exe, &user.unwrap_or_default()))
                ),
                // a notify we can't read: leave it to Codex
                _ => String::new(),
            }
        }
        _ => String::new(),
    };
    if extra.is_empty() {
        line.to_string()
    } else {
        format!("{q} {extra}{rest}")
    }
}

fn take_events() -> Vec<Event> {
    EVENTS
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|rx| rx.try_iter().collect()))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The helper process
// ---------------------------------------------------------------------------

/// Started as `foxlayers --agent-hook [task] [-- user notify argv…] [json]`? Forward the event to
/// the app and return the exit code (always 0: a hook must never break the agent). `None` for
/// a normal start.
pub fn client_main() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some(FLAG) {
        return None;
    }
    let rest = &args[1..];
    // Codex appends its JSON as the last argument; Claude writes it to stdin
    let from_arg = rest
        .last()
        .filter(|a| a.trim_start().starts_with('{'))
        .cloned();
    let json = match &from_arg {
        Some(j) => j.clone(),
        None => {
            let mut s = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut s);
            s
        }
    };
    let task = rest
        .first()
        .and_then(|a| a.parse::<u64>().ok())
        .or_else(|| std::env::var(ENV_TASK).ok()?.parse().ok());
    if let (Some(task), Ok(port), Ok(token)) = (
        task,
        std::env::var(ENV_PORT).map(|p| p.parse::<u16>().unwrap_or(0)),
        std::env::var(ENV_TOKEN),
    ) {
        let _ = deliver(port, &token, task, &json);
    }
    // the user's own Codex notify program, chained: `-- prog args…`, JSON last
    if let (Some(i), Some(j)) = (rest.iter().position(|a| a == "--"), &from_arg) {
        let user: Vec<&String> = rest[i + 1..rest.len() - 1].iter().collect();
        if let Some((prog, a)) = user.split_first() {
            let _ = std::process::Command::new(prog)
                .args(a)
                .arg(j)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }
    Some(0)
}

// ---------------------------------------------------------------------------
// Chats
// ---------------------------------------------------------------------------

impl Task {
    /// Board column from the hooks (1 working, 2 needs you), if they say anything.
    pub(super) fn hook_column(&self) -> Option<usize> {
        match self.x.hook {
            State::Working if self.runner.is_none() => Some(1),
            State::NeedsInput(_) => Some(2),
            _ => None,
        }
    }

    /// Status for the sidebar: an agent busy in its own terminal counts as working.
    pub(super) fn row_status(&self) -> Status {
        if self.x.hook == State::Working && self.runner.is_none() && self.status == Status::Idle {
            Status::Running
        } else {
            self.status
        }
    }

    pub(super) fn needs_you(&self) -> bool {
        matches!(self.x.hook, State::NeedsInput(_))
    }

    /// Status text from the hooks for the header and the board cards (None = the usual one).
    pub(super) fn hook_label(
        &self,
        p: &crate::theme::Palette,
    ) -> Option<(String, eframe::egui::Color32)> {
        if self.runner.is_some() {
            return None;
        }
        match &self.x.hook {
            State::Working => Some(("working in its terminal".into(), p.accent_hover)),
            State::NeedsInput(why) => Some((
                format!("⏸ needs your input — {}", super::first_line(why, 60)),
                p.yellow,
            )),
            _ => None,
        }
    }
}

impl Agents {
    /// What the agents' hooks reported: chat states, and notifications (title, text, chat).
    pub fn poll_hooks(&mut self) -> Vec<(String, String, u64)> {
        let events = take_events();
        let mut out = Vec::new();
        for ev in events {
            let id = ev.task;
            if let Some((title, text)) = self.on_hook(ev) {
                out.push((title, text, id));
            }
        }
        out
    }

    /// Dev only (`FOXGIT_DEMO=needsyou`, after `demo_fill`): one terminal chat waiting for a
    /// permission, one busy in its terminal.
    #[cfg(debug_assertions)]
    pub fn demo_hooks(&mut self) {
        let ids: Vec<(u64, String)> = self.tasks.iter().map(|t| (t.id, t.title.clone())).collect();
        for (id, title) in ids {
            let kind = if title.starts_with("Write tests") {
                Kind::NeedsInput("Claude needs your permission to use Bash".into())
            } else if title.starts_with("Why is checkout") {
                Kind::Working
            } else {
                continue;
            };
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.mode = super::StartMode::Terminal;
            }
            let _ = self.on_hook(Event { task: id, kind });
        }
    }

    pub(super) fn on_hook(&mut self, ev: Event) -> Option<(String, String)> {
        let t = self.tasks.iter_mut().find(|t| t.id == ev.task)?;
        // a review by another agent runs in the same environment: not this chat's state
        if t.x.reviewer.is_some() {
            return None;
        }
        let headless = t.runner.is_some();
        match ev.kind {
            Kind::Working => {
                if !headless {
                    t.x.hook = State::Working;
                }
                None
            }
            Kind::NeedsInput(why) => {
                let first = !matches!(&t.x.hook, State::NeedsInput(w) if *w == why);
                t.x.hook = State::NeedsInput(why.clone());
                if !first {
                    return None;
                }
                t.push(Role::Info, format!("⏸ {why}"));
                Some((
                    format!("{} needs you", t.kind.name()),
                    format!("“{}” needs your input — {why}", t.title),
                ))
            }
            Kind::Done(last) => {
                if headless {
                    return None; // the run's own exit says it
                }
                t.x.hook = State::Done;
                t.refresh_changes();
                t.review.invalidate();
                let (files, commits) = t.changes;
                let words = last
                    .map(|l| format!(": {}", super::first_line(&l, 100)))
                    .unwrap_or_default();
                Some((
                    format!("{} finished", t.kind.name()),
                    if files + commits > 0 {
                        format!("“{}” is ready for review — {files} file(s), {commits} commit(s){words}", t.title)
                    } else {
                        format!("“{}” is waiting for you{words}", t.title)
                    },
                ))
            }
            Kind::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_payloads() {
        // Claude Code hook inputs (code.claude.com/docs/en/hooks)
        assert_eq!(
            parse_payload(
                r#"{"session_id":"abc123","transcript_path":"/x.jsonl","cwd":"/w","hook_event_name":"Notification","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#
            ),
            Kind::NeedsInput("Claude needs your permission to use Bash".into())
        );
        assert_eq!(
            parse_payload(
                r#"{"hook_event_name":"Notification","message":"Claude is waiting for your input","notification_type":"idle_prompt"}"#
            ),
            Kind::NeedsInput("Claude is waiting for your input".into())
        );
        assert_eq!(
            parse_payload(
                r#"{"hook_event_name":"Notification","message":"Logged in","notification_type":"auth_success"}"#
            ),
            Kind::Other
        );
        assert_eq!(
            parse_payload(
                r#"{"hook_event_name":"Notification","message":"Claude needs your permission"}"#
            ),
            Kind::NeedsInput("Claude needs your permission".into())
        );
        assert_eq!(
            parse_payload(
                r#"{"session_id":"abc123","hook_event_name":"Stop","stop_hook_active":true,"last_assistant_message":"I've completed the refactoring."}"#
            ),
            Kind::Done(Some("I've completed the refactoring.".into()))
        );
        assert_eq!(
            parse_payload(r#"{"hook_event_name":"UserPromptSubmit","prompt":"go"}"#),
            Kind::Working
        );
        assert_eq!(
            parse_payload(
                r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm -rf build"}}"#
            ),
            Kind::NeedsInput("Claude needs your permission to use Bash".into())
        );
        // Codex notify payload (openai/codex legacy_notify.rs)
        assert_eq!(
            parse_payload(
                r#"{"type":"agent-turn-complete","thread-id":"b5f6","turn-id":"12345","cwd":"/w","input-messages":["Rename foo"],"last-assistant-message":"Rename complete."}"#
            ),
            Kind::Done(Some("Rename complete.".into()))
        );
        assert_eq!(parse_payload("not json"), Kind::Other);
    }

    #[test]
    fn settings_and_notify_builders() {
        let s = claude_settings(Path::new("/Applications/Fox Git.app/foxgit"));
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        for ev in [
            "UserPromptSubmit",
            "PermissionRequest",
            "Notification",
            "Stop",
        ] {
            let cmd = v["hooks"][ev][0]["hooks"][0]["command"].as_str().unwrap();
            assert_eq!(v["hooks"][ev][0]["hooks"][0]["type"], "command");
            if cfg!(unix) {
                assert_eq!(cmd, "'/Applications/Fox Git.app/foxgit' --agent-hook");
            }
        }
        assert_eq!(
            parse_notify("model = \"o3\"\nnotify = [\"notify-send\", \"Codex\"]\n"),
            Ok(Some(vec!["notify-send".into(), "Codex".into()]))
        );
        assert_eq!(
            parse_notify("model = \"o3\"\n[tui]\nnotify = [\"x\"]\n"),
            Ok(None),
            "only the top level"
        );
        assert_eq!(parse_notify("notify = ['single', 'quoted']"), Err(()));
        assert_eq!(parse_notify(""), Ok(None));
        assert_eq!(
            codex_notify_arg(
                Path::new("/bin/foxgit"),
                &["notify-send".into(), "Codex \"x\"".into()]
            ),
            r#"notify=["/bin/foxgit","--agent-hook","--","notify-send","Codex \"x\""]"#
        );
        assert_eq!(
            codex_notify_arg(Path::new("/bin/foxgit"), &[]),
            r#"notify=["/bin/foxgit","--agent-hook"]"#
        );
    }

    #[test]
    fn tcp_round_trip_needs_the_token() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let rx = serve(l, "s3cret".into(), || {});
        deliver(
            port,
            "s3cret",
            7,
            r#"{"hook_event_name":"Stop","last_assistant_message":"done"}"#,
        )
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event {
                task: 7,
                kind: Kind::Done(Some("done".into()))
            }
        );
        // a wrong token is dropped
        deliver(port, "nope", 7, r#"{"hook_event_name":"Stop"}"#).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn hooks_move_a_chat_on_the_board() {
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
        let ctx = eframe::egui::Context::default();
        let mut agents = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        let wt_root = tempfile::tempdir().unwrap();
        agents.worktree_root = wt_root.path().to_path_buf();
        let id = agents.demo_fill(r, "demo", "main", "chat").unwrap();
        let row = |a: &Agents| {
            a.all_rows()
                .into_iter()
                .find(|(p, x)| p == r && x.id == id)
                .unwrap()
                .1
        };
        assert!(!row(&agents).needs);
        assert_eq!(
            agents.on_hook(Event {
                task: id,
                kind: Kind::Working
            }),
            None
        );
        assert_eq!(row(&agents).status, Status::Running, "busy in its terminal");
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.hook_column(), Some(1));
        let note = agents
            .on_hook(Event {
                task: id,
                kind: Kind::NeedsInput("Claude needs your permission to use Bash".into()),
            })
            .unwrap();
        assert!(note.1.contains("needs your input"), "{note:?}");
        assert!(row(&agents).needs);
        assert_eq!(
            agents
                .tasks
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .hook_column(),
            Some(2)
        );
        // the same prompt again: no second notification
        assert!(agents
            .on_hook(Event {
                task: id,
                kind: Kind::NeedsInput("Claude needs your permission to use Bash".into())
            })
            .is_none());
        // done, with changes in its copy → Review
        let done = agents
            .on_hook(Event {
                task: id,
                kind: Kind::Done(Some("All set.".into())),
            })
            .unwrap();
        assert!(done.1.contains("ready for review"), "{done:?}");
        let t = agents.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.hook_column(), None, "falls back to its changes: Review");
        assert!(!row(&agents).needs);
        // unknown chats are ignored
        assert!(agents
            .on_hook(Event {
                task: 999,
                kind: Kind::Working
            })
            .is_none());
    }
}
