//! Signing in to the agent CLIs.
//!
//! - [`failed_text`] (and Claude Code's `"error": "authentication_failed"`): a run that failed
//!   because the agent isn't signed in becomes `Ev::SignIn` → a card in the chat with Sign in,
//!   a sign-in that's already on this computer, and Try again (`workbench/convo.rs`).
//! - [`state`]: signed in or not, per agent and config folder — the CLI's own status command
//!   ([`clis::auth`]) on a thread, cached for a while; New chat, Home and Settings read it too.
//! - [`Flow`]: the Sign in window — the CLI's own login command in a terminal, checked again
//!   when it ends; the chat that asked then sends its message again.
//! - [`found`]: Claude Code sign-ins in other config folders (FoxLayers profiles, Orca's
//!   profiles): "Use this sign-in" points the chat — and new chats — at that folder.
//! - [`local`] / [`terminal_only`]: `/login` typed in a message box, and the slash commands only
//!   the agent's own full-screen interface has.

use super::{clis, shell_quote, AgentKind};
use crate::prompts::Profile;
use crate::theme::pal;
use eframe::egui;
use egui::RichText;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Is the agent signed in (for one config folder)?
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Its status command is running.
    Checking,
    /// Signed in — "n@x.com · Team" (may be empty).
    In(String),
    Out,
    /// It can't tell: the agent has no status command, or it failed.
    Unknown,
}

// ---------------------------------------------------------------------------
// What the agents say
// ---------------------------------------------------------------------------

/// An agent's error that means "sign in first" (Claude Code, Codex, and the usual wording of
/// the others). Only read on errors — never on what the agent answers.
pub fn failed_text(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not logged in",
        "please run /login",
        "invalid api key",
        "oauth token has expired",
        "oauth token revoked",
        "401 unauthorized",
        "missing bearer",
        "run `codex login`",
        "please log in",
        "please sign in",
        "login required",
        "not authenticated",
        "authentication required",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// "/status isn't available in this environment." (Claude Code, headless) → "/status".
pub fn terminal_only(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.strip_prefix('/')?;
    let (cmd, tail) = rest.split_once(char::is_whitespace)?;
    let tail = tail.trim().trim_end_matches('.').to_lowercase();
    let fits = !cmd.is_empty()
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':');
    (fits
        && (tail == "isn't available in this environment"
            || tail == "is not available in this environment"))
        .then(|| format!("/{cmd}"))
}

/// A message FoxLayers answers itself instead of sending it to the headless agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Local {
    /// `/login`: the Sign in window (or the agent's own interface, for CLIs without a login
    /// command).
    Login,
    /// A command only the agent's own full-screen interface has: open it with the command.
    Terminal(String),
}

/// `/login`, or one of the agent's terminal-only commands (`clis::terminal_commands`) — the
/// whole message, nothing else in it.
pub fn local(kind: AgentKind, msg: &str) -> Option<Local> {
    let t = msg.trim();
    let word = t.strip_prefix('/')?;
    if word.is_empty() || t.contains('\n') {
        return None;
    }
    let (cmd, args) = word.split_once(' ').unwrap_or((word, ""));
    let cmd = cmd.to_lowercase();
    if matches!(cmd.as_str(), "login" | "signin" | "sign-in") && args.trim().is_empty() {
        return Some(Local::Login);
    }
    clis::terminal_commands(kind)
        .contains(&cmd.as_str())
        .then(|| Local::Terminal(t.to_string()))
}

/// Commands the `/` menu offers before the snippets: what each does in a FoxLayers chat.
pub fn commands(kind: AgentKind) -> Vec<(&'static str, String)> {
    let name = kind.name();
    let mut v = vec![("/login", format!("Sign in to {name}"))];
    if kind == AgentKind::Claude {
        v.extend([
            (
                "/status",
                format!("Account and settings — in {name}'s own interface"),
            ),
            ("/context", "What fills the context window".to_string()),
            ("/compact", "Shorten the conversation so far".to_string()),
            ("/cost", "What this conversation used".to_string()),
            ("/mcp", "Its MCP servers".to_string()),
        ]);
    }
    v
}

// ---------------------------------------------------------------------------
// Signed in or not (cached per agent + config folder)
// ---------------------------------------------------------------------------

type Key = (String, String);

/// One config folder's answer: the last one (kept on screen while it's asked again).
struct Entry {
    state: State,
    at: Instant,
    busy: bool,
    /// Bumped by `forget`: an answer from a check started before that is dropped.
    gen: u64,
}

fn cache() -> &'static Mutex<HashMap<Key, Entry>> {
    static C: OnceLock<Mutex<HashMap<Key, Entry>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// The config folder `envs` point the agent at ("" = its own default).
pub fn config_of(kind: AgentKind, envs: &[(String, String)]) -> String {
    let var = clis::config_env(kind);
    envs.iter()
        .rev()
        .find(|(k, _)| !var.is_empty() && k == var)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

/// The environment that points `kind` at `dir` ("" = its default: nothing).
pub fn envs_for(kind: AgentKind, dir: &str) -> Vec<(String, String)> {
    let var = clis::config_env(kind);
    if var.is_empty() || dir.is_empty() {
        Vec::new()
    } else {
        vec![(var.to_string(), dir.to_string())]
    }
}

fn key(kind: AgentKind, envs: &[(String, String)]) -> Key {
    (kind.name().to_string(), config_of(kind, envs))
}

/// How long an answer holds: a sign-in rarely ends by itself; "not signed in" may change in
/// another window at any time.
fn fresh_for(s: &State) -> Duration {
    match s {
        State::In(_) => Duration::from_secs(600),
        State::Out => Duration::from_secs(20),
        State::Unknown => Duration::from_secs(60),
        State::Checking => Duration::MAX,
    }
}

/// Signed in or not (never blocks: `Checking` while the CLI's status command runs on a
/// thread the first time; `Unknown` for agents that have none).
pub fn state(kind: AgentKind, exe: &Path, envs: &[(String, String)], ctx: &egui::Context) -> State {
    let Some(auth) = clis::auth(kind) else {
        return State::Unknown;
    };
    let k = key(kind, envs);
    let Ok(mut c) = cache().lock() else {
        return State::Unknown;
    };
    let e = c.entry(k.clone()).or_insert(Entry {
        state: State::Checking,
        at: Instant::now(),
        busy: false,
        gen: 0,
    });
    let stale = e.state == State::Checking || e.at.elapsed() >= fresh_for(&e.state);
    if !e.busy && stale {
        e.busy = true;
        let gen = e.gen;
        let (exe, envs, ctx) = (exe.to_path_buf(), envs.to_vec(), ctx.clone());
        std::thread::spawn(move || {
            let s = run_status(kind, &exe, &envs, auth.status);
            if let Ok(mut c) = cache().lock() {
                if let Some(e) = c.get_mut(&k) {
                    if e.gen == gen {
                        e.state = s;
                        e.at = Instant::now();
                        e.busy = false;
                    }
                }
            }
            ctx.request_repaint();
        });
    }
    e.state.clone()
}

/// Ask again (after a sign-in, `/logout`, a run that said "not signed in"): `Checking` until
/// the new answer is in.
pub fn forget(kind: AgentKind, envs: &[(String, String)]) {
    if let Ok(mut c) = cache().lock() {
        if let Some(e) = c.get_mut(&key(kind, envs)) {
            e.gen += 1;
            e.busy = false;
            e.state = State::Checking;
        }
    }
}

/// What a run just showed (it failed: not signed in) — no need to ask.
pub fn learn(kind: AgentKind, envs: &[(String, String)], s: State) {
    if let Ok(mut c) = cache().lock() {
        let e = c.entry(key(kind, envs)).or_insert(Entry {
            state: State::Checking,
            at: Instant::now(),
            busy: false,
            gen: 0,
        });
        e.gen += 1;
        e.busy = false;
        e.state = s;
        e.at = Instant::now();
    }
}

/// Run the status command (≤ 20 s).
fn run_status(kind: AgentKind, exe: &Path, envs: &[(String, String)], args: &[&str]) -> State {
    let mut c = std::process::Command::new(exe);
    c.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    let Ok(mut child) = c.spawn() else {
        return State::Unknown;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return State::Unknown;
            }
        }
    }
    let Ok(out) = child.wait_with_output() else {
        return State::Unknown;
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    match clis::parse_auth(kind, out.status.code(), &text) {
        Ok(Some(who)) => State::In(who),
        Ok(None) => State::Out,
        Err(_) => State::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Sign-ins already on this computer
// ---------------------------------------------------------------------------

/// A config folder the agent is signed in to (or being checked).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// "" = the agent's own default settings.
    pub dir: String,
    /// "Orca profile", "Profile “work”", "Claude Code's own settings".
    pub place: String,
    /// The FoxLayers profile that already points there.
    pub profile: Option<String>,
    pub state: State,
}

impl Found {
    /// One line for a menu: "Orca profile — n@x.com · Team".
    pub fn label(&self) -> String {
        match &self.state {
            State::In(who) if !who.is_empty() => format!("{} — {who}", self.place),
            _ => self.place.clone(),
        }
    }
}

/// Orca's Claude Code profiles: `~/Library/Application Support/orca/claude-profiles/*/home`
/// (read once a minute).
fn orca_dirs() -> Vec<PathBuf> {
    type Listed = Option<(Instant, Vec<PathBuf>)>;
    static C: OnceLock<Mutex<Listed>> = OnceLock::new();
    let c = C.get_or_init(Default::default);
    if let Ok(g) = c.lock() {
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < Duration::from_secs(60) {
                return v.clone();
            }
        }
    }
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let root = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("orca")
            .join("claude-profiles");
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                let d = e.path().join("home");
                if d.is_dir() {
                    v.push(d);
                }
            }
        }
    }
    v.sort();
    if let Ok(mut g) = c.lock() {
        *g = Some((Instant::now(), v.clone()));
    }
    v
}

/// Where else `kind` could run signed in: its default settings, FoxLayers profiles, Orca's
/// profiles — except `current` (the config folder in use). Checked on threads; the ones not
/// signed in are left out.
pub fn found(
    kind: AgentKind,
    exe: &Path,
    profiles: &[Profile],
    current: &str,
    ctx: &egui::Context,
) -> Vec<Found> {
    if clis::auth(kind).is_none() {
        return Vec::new();
    }
    let mut places: Vec<(String, String, Option<String>)> = vec![(
        String::new(),
        format!("{}'s own settings", kind.name()),
        None,
    )];
    for p in profiles.iter().filter(|p| p.kind == kind) {
        places.push((
            p.dir.display().to_string(),
            format!("Profile “{}”", p.name),
            Some(p.name.clone()),
        ));
    }
    if kind == AgentKind::Claude {
        let orca = orca_dirs();
        let n = orca.len();
        for (i, d) in orca.into_iter().enumerate() {
            let dir = d.display().to_string();
            if places.iter().any(|(x, _, _)| *x == dir) {
                continue;
            }
            let place = if n > 1 {
                format!("Orca profile {}", i + 1)
            } else {
                "Orca profile".to_string()
            };
            places.push((dir, place, None));
        }
    }
    places
        .into_iter()
        .filter(|(dir, _, _)| dir != current)
        .map(|(dir, place, profile)| {
            let state = state(kind, exe, &envs_for(kind, &dir), ctx);
            Found {
                dir,
                place,
                profile,
                state,
            }
        })
        .filter(|f| matches!(f.state, State::In(_) | State::Checking))
        .collect()
}

/// A FoxLayers profile name for a sign-in found elsewhere ("Orca · n@x.com"), not taken yet.
pub fn profile_name(f: &Found, taken: &[String]) -> String {
    let who = match &f.state {
        State::In(w) => w.split(" · ").next().unwrap_or("").to_string(),
        _ => String::new(),
    };
    let base = match (f.place.starts_with("Orca"), who.is_empty()) {
        (true, false) => format!("Orca · {who}"),
        (true, true) => "Orca".to_string(),
        (false, false) => who,
        (false, true) => "Signed in".to_string(),
    };
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

// ---------------------------------------------------------------------------
// The Sign in window
// ---------------------------------------------------------------------------

/// The agent's own login command in a terminal, and what came of it.
pub struct Flow {
    pub kind: AgentKind,
    exe: PathBuf,
    envs: Vec<(String, String)>,
    /// Which settings it signs in to ("Claude Code's own settings", "the profile “work”").
    pub place: String,
    term: Option<crate::terminal::Terminal>,
    error: Option<String>,
    /// The chat that asked: it sends its message again once signed in.
    pub chat: Option<u64>,
    /// The login command ended (and the state was asked again).
    ended: bool,
    /// Signed in was reported once.
    told: bool,
}

/// What the Sign in window wants.
#[derive(Debug, PartialEq)]
pub enum FlowOut {
    Nothing,
    Close,
    /// Signed in — the chat that asked can send its message again (the window closes).
    SignedIn,
    /// Use a sign-in that's already on this computer instead.
    Use(Found),
}

impl Flow {
    /// Start the login command (`clis::auth(kind)` must be Some).
    pub fn start(
        kind: AgentKind,
        exe: &Path,
        envs: Vec<(String, String)>,
        place: String,
        chat: Option<u64>,
        ctx: &egui::Context,
    ) -> Flow {
        let mut f = Flow {
            kind,
            exe: exe.to_path_buf(),
            envs,
            place,
            term: None,
            error: None,
            chat,
            ended: false,
            told: false,
        };
        f.restart(ctx);
        f
    }

    /// Dev only (`FOXGIT_DEMO=…,signin:window`): the window with a stand-in command — nothing
    /// signs in, no browser opens.
    #[cfg(debug_assertions)]
    pub fn demo(kind: AgentKind, place: String, chat: Option<u64>, ctx: &egui::Context) -> Flow {
        let home = std::env::temp_dir();
        let term = crate::terminal::Terminal::spawn_with_env(&home, ctx, &[]).ok().map(|mut t| {
            t.run_line("clear; printf '%s\\n' '(demo) claude auth login' '' 'Opening your browser to sign in…' ''; sleep 600");
            t
        });
        Flow {
            kind,
            exe: PathBuf::from("claude"),
            envs: Vec::new(),
            place,
            term,
            error: None,
            chat,
            ended: false,
            told: false,
        }
    }

    fn restart(&mut self, ctx: &egui::Context) {
        self.ended = false;
        self.told = false;
        self.error = None;
        let Some(auth) = clis::auth(self.kind) else {
            self.error = Some(format!("{} has no sign-in command", self.kind.name()));
            return;
        };
        // a profile's folder may not exist yet
        let dir = config_of(self.kind, &self.envs);
        if !dir.is_empty() {
            let _ = std::fs::create_dir_all(&dir);
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        match crate::terminal::Terminal::spawn_with_env(&home, ctx, &self.envs) {
            Ok(mut t) => {
                // the shell ends with the command: that's how the window knows it's over
                t.run_line(&format!(
                    "{} {}{}",
                    shell_quote(&self.exe.to_string_lossy()),
                    auth.login.join(" "),
                    if cfg!(windows) { " & exit" } else { "; exit" }
                ));
                self.term = Some(t);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The window. `others` = sign-ins already on this computer (`found`).
    pub fn ui(&mut self, ctx: &egui::Context, others: &[Found]) -> FlowOut {
        let mut out = FlowOut::Nothing;
        let mut open = true;
        let running = self.term.as_ref().is_some_and(|t| !t.exited());
        if !running && !self.ended && self.term.is_some() {
            self.ended = true;
            forget(self.kind, &self.envs);
        }
        let now = if self.ended {
            state(self.kind, &self.exe, &self.envs, ctx)
        } else {
            State::Checking
        };
        if self.ended && matches!(now, State::In(_)) && self.chat.is_some() && !self.told {
            self.told = true;
            return FlowOut::SignedIn;
        }
        egui::Window::new(format!("Sign in to {}", self.kind.name()))
            .id(egui::Id::unique("agent_signin_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([660.0, 470.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .min_width(480.0)
            .show(ctx, |ui| {
                let p = pal(ui);
                ui.label(
                    RichText::new(format!(
                        "FoxLayers runs {} with {}. Its own sign-in runs below — it may open your browser; come back here when it says you're in.",
                        self.kind.name(),
                        self.place
                    ))
                    .color(p.subtext),
                );
                ui.add_space(8.0);
                if let Some(e) = &self.error {
                    ui.label(RichText::new(format!("⚠ {e}")).color(p.red));
                }
                if let Some(t) = &mut self.term {
                    let h = (ui.available_height() - 120.0).clamp(180.0, 420.0);
                    egui::Frame::new()
                        .fill(p.crust)
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| t.ui(ui));
                        });
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| match (&now, self.ended) {
                    (_, false) => {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(
                            RichText::new("Waiting for the sign-in to finish…").color(p.subtext),
                        );
                    }
                    (State::Checking, true) => {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new("Checking…").color(p.subtext));
                    }
                    (State::In(who), true) => {
                        let who = if who.is_empty() {
                            String::new()
                        } else {
                            format!(" as {who}")
                        };
                        ui.label(
                            RichText::new(format!("✔ Signed in{who}."))
                                .strong()
                                .color(p.green),
                        );
                        if ui.button("Done").clicked() {
                            out = FlowOut::Close;
                        }
                    }
                    (_, true) => {
                        ui.label(
                            RichText::new(format!(
                                "✗ {} still isn't signed in.",
                                self.kind.name()
                            ))
                            .color(p.red),
                        );
                        if ui.button("Sign in again").clicked() {
                            self.restart(ui.ctx());
                        }
                    }
                });
                if !others.is_empty() && !matches!(now, State::In(_)) {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.label(
                        RichText::new("Or use a sign-in that's already on this computer:")
                            .color(p.subtext),
                    );
                    for f in others {
                        ui.horizontal(|ui| {
                            if f.state == State::Checking {
                                ui.add(egui::Spinner::new().size(12.0));
                                ui.label(RichText::new(&f.place).color(p.faint));
                            } else {
                                ui.label(RichText::new(f.label()).color(p.text));
                                if ui
                                    .button("Use it")
                                    .on_hover_text(if f.dir.is_empty() {
                                        format!("Run {} with its own settings", self.kind.name())
                                    } else {
                                        format!("Run {} with the settings in {}", self.kind.name(), f.dir)
                                    })
                                    .clicked()
                                {
                                    out = FlowOut::Use(f.clone());
                                }
                            }
                        });
                    }
                }
            });
        if !open {
            out = FlowOut::Close;
        }
        out
    }
}

/// "Claude Code's own settings" / "the profile “work”" — which settings a run uses.
pub fn place_of(kind: AgentKind, profile: Option<&str>) -> String {
    match profile {
        Some(n) => format!("the profile “{n}”"),
        None => format!("{}'s own settings", kind.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_that_mean_sign_in_first() {
        // Claude Code 2.1, not signed in (stream-json result / assistant text)
        assert!(failed_text("Not logged in · Please run /login"));
        assert!(failed_text("Invalid API key · Please run /login"));
        assert!(failed_text(
            "OAuth token has expired. Please obtain a new token or refresh your existing token."
        ));
        // Codex 0.172 without a sign-in (its `error` events)
        assert!(failed_text("Reconnecting... 2/5 (unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: wss://api.openai.com/v1/responses)"));
        assert!(!failed_text("The build failed: 3 tests"));
        assert!(!failed_text("Rate limit reached"));
    }

    #[test]
    fn commands_only_the_agents_own_interface_has() {
        assert_eq!(
            terminal_only("/status isn't available in this environment."),
            Some("/status".into())
        );
        assert_eq!(
            terminal_only("/release-notes isn't available in this environment."),
            Some("/release-notes".into())
        );
        assert_eq!(
            terminal_only("/login isn't available in this environment."),
            Some("/login".into())
        );
        assert_eq!(terminal_only("Not logged in · Please run /login"), None);
        assert_eq!(terminal_only("/status is fine"), None);
        assert_eq!(
            terminal_only("/ isn't available in this environment."),
            None
        );
    }

    #[test]
    fn messages_foxlayers_answers_itself() {
        assert_eq!(local(AgentKind::Claude, "/login"), Some(Local::Login));
        assert_eq!(local(AgentKind::Codex, "  /login \n"), Some(Local::Login));
        assert_eq!(local(AgentKind::Claude, "/Login"), Some(Local::Login));
        assert_eq!(
            local(AgentKind::Claude, "/status"),
            Some(Local::Terminal("/status".into()))
        );
        assert_eq!(
            local(AgentKind::Claude, "/add-dir ../shared"),
            Some(Local::Terminal("/add-dir ../shared".into()))
        );
        // headless Claude Code runs these itself
        assert_eq!(local(AgentKind::Claude, "/compact"), None);
        assert_eq!(local(AgentKind::Claude, "/model sonnet"), None);
        // a message that only mentions a command, or a command with more text after it
        assert_eq!(local(AgentKind::Claude, "please /login"), None);
        assert_eq!(local(AgentKind::Claude, "/login\nand then fix it"), None);
        assert_eq!(local(AgentKind::Codex, "/status"), None);
    }

    #[test]
    fn status_answers() {
        // `claude auth status --json`, signed in / not (Claude Code 2.1.330)
        let yes = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"n@x.com","orgId":"o1","orgName":"n@x.com's Organization","subscriptionType":"team"}"#;
        assert_eq!(
            clis::parse_auth(AgentKind::Claude, Some(0), yes),
            Ok(Some("n@x.com · n@x.com's Organization · Team".into()))
        );
        let no = r#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#;
        assert_eq!(clis::parse_auth(AgentKind::Claude, Some(1), no), Ok(None));
        assert_eq!(
            clis::parse_auth(
                AgentKind::Claude,
                Some(1),
                "Not logged in. Run claude auth login to authenticate."
            ),
            Ok(None)
        );
        // `codex login status` (Codex 0.172)
        assert_eq!(
            clis::parse_auth(AgentKind::Codex, Some(0), "Logged in using ChatGPT\n"),
            Ok(Some("ChatGPT".into()))
        );
        assert_eq!(
            clis::parse_auth(AgentKind::Codex, Some(1), "Not logged in\n"),
            Ok(None)
        );
        assert!(clis::parse_auth(AgentKind::Codex, None, "").is_err());
    }

    #[test]
    fn config_folders_and_profile_names() {
        let envs = vec![
            ("FOXGIT_PORT".to_string(), "4100".to_string()),
            ("CLAUDE_CONFIG_DIR".to_string(), "/p/work".to_string()),
        ];
        assert_eq!(config_of(AgentKind::Claude, &envs), "/p/work");
        assert_eq!(config_of(AgentKind::Codex, &envs), "");
        assert_eq!(envs_for(AgentKind::Claude, ""), Vec::new());
        assert_eq!(
            envs_for(AgentKind::Codex, "/c"),
            vec![("CODEX_HOME".to_string(), "/c".to_string())]
        );
        let orca = Found {
            dir: "/o/home".into(),
            place: "Orca profile".into(),
            profile: None,
            state: State::In("n@x.com · Team".into()),
        };
        assert_eq!(orca.label(), "Orca profile — n@x.com · Team");
        assert_eq!(profile_name(&orca, &[]), "Orca · n@x.com");
        assert!(commands(AgentKind::Claude)
            .iter()
            .any(|(c, _)| *c == "/login"));
        assert_eq!(commands(AgentKind::Codex).len(), 1);
        assert_eq!(
            profile_name(&orca, &["Orca · n@x.com".to_string()]),
            "Orca · n@x.com (2)"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_sign_in_window_runs_the_login_and_asks_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("signed-in");
        let exe = dir.path().join("claude");
        // a stand-in `claude`: `auth login` signs in, `auth status --json` says so afterwards
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\nif [ \"$1 $2\" = 'auth login' ]; then echo 'Login successful.'; touch '{m}'; exit 0; fi\nif [ -f '{m}' ]; then echo '{{\"loggedIn\":true,\"email\":\"a@b.c\",\"subscriptionType\":\"pro\"}}'; exit 0; fi\necho '{{\"loggedIn\":false}}'; exit 1\n",
                m = mark.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = egui::Context::default();
        // a config folder of its own: nothing cached for it
        let cfg = dir.path().join("cfg").display().to_string();
        let envs = envs_for(AgentKind::Claude, &cfg);
        let mut f = Flow::start(
            AgentKind::Claude,
            &exe,
            envs.clone(),
            "test".into(),
            Some(7),
            &ctx,
        );
        let mut out = FlowOut::Nothing;
        for _ in 0..1200 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| out = f.ui(ui.ctx(), &[]))
                .drop_without_applying_deltas();
            if out != FlowOut::Nothing {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(out, FlowOut::SignedIn, "the chat is told it can send again");
        assert!(mark.exists(), "the login command ran");
        assert!(
            std::path::Path::new(&cfg).is_dir(),
            "a profile's folder is made first"
        );
        assert_eq!(
            state(AgentKind::Claude, &exe, &envs, &ctx),
            State::In("a@b.c · Pro".into())
        );
    }

    /// This computer's agent CLIs, read only (`auth status` / `login status`):
    /// `cargo test signin_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn signin_live() {
        for kind in [AgentKind::Claude, AgentKind::Codex] {
            let Some(exe) = kind.find() else {
                println!("{}: not installed", kind.name());
                continue;
            };
            let auth = clis::auth(kind).unwrap();
            let mut dirs = vec![String::new()];
            if kind == AgentKind::Claude {
                dirs.extend(orca_dirs().iter().map(|d| d.display().to_string()));
            }
            for d in dirs {
                let s = run_status(kind, &exe, &envs_for(kind, &d), auth.status);
                println!(
                    "{} [{}]: {s:?}",
                    kind.name(),
                    if d.is_empty() { "default" } else { &d }
                );
                assert_ne!(s, State::Unknown, "its answer should parse");
            }
        }
    }
}
