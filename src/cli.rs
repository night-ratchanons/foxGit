//! `foxlayers` on the command line — so scripts and AI agents can drive FoxLayers (like Orca's CLI
//! or Tower's): `foxlayers status`, `foxlayers diff --file f`, `foxlayers agent new --prompt …` and so
//! on. Commands go to the running FoxLayers over the single-instance localhost connection
//! (`instance.rs`): one line `@{json request}`, answered with one JSON line. A plain
//! `foxlayers <path>…` still sends a list of paths, the old way, and old clients keep working.
//!
//! [`main`] runs before any window opens: it either handles a command and says how to exit, or
//! hands the paths to open over to the GUI start-up. The parsing and the protocol are pure and
//! unit-tested; the app answers in `app/remote.rs`. `foxlayers mcp` serves the same operations as
//! MCP tools on stdio (`mcp.rs`-style, serde_json only).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

pub const USAGE: &str = "\
Usage:
  foxlayers [<path>…]                     open folders as tabs (in the running FoxLayers if any)
  foxlayers open <path>…                  the same
  foxlayers status [--json]               open projects: branch, ahead / behind, changes
  foxlayers diff [<repo>] [--file <f>]    show Changes (focused on a file)
  foxlayers log [<repo>] [--file <f>]     show History (or the history of a file)
  foxlayers agent new [<repo>] --prompt <text|-> [--agent <name>] [--model <m>] [--base <branch>]
                                       start an agent chat (- reads the prompt from stdin)
  foxlayers agent list [--json]           agent chats of every repository
  foxlayers pr new [<repo>]               the New pull request form for the current branch
  foxlayers mcp                           an MCP server on stdio: these commands as tools
  foxlayers --help | --version

<repo> is the repository of the current folder unless given. Commands that show something
start FoxLayers when it isn't running; `status` and `agent list` need it running.";

/// What the running app is asked to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Open {
        paths: Vec<String>,
    },
    Diff {
        repo: String,
        #[serde(default)]
        file: Option<String>,
    },
    Log {
        repo: String,
        #[serde(default)]
        file: Option<String>,
    },
    AgentNew {
        repo: String,
        prompt: String,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        base: Option<String>,
    },
    AgentList,
    PrNew {
        repo: String,
    },
    Status,
}

impl Request {
    /// Shows something in the window (so it's worth starting FoxLayers for it).
    pub fn is_gui(&self) -> bool {
        !matches!(self, Request::Status | Request::AgentList | Request::Ping)
    }

    /// The repository the command is about (to open when FoxLayers has to be started).
    fn repo(&self) -> Option<&str> {
        match self {
            Request::Diff { repo, .. }
            | Request::Log { repo, .. }
            | Request::AgentNew { repo, .. }
            | Request::PrNew { repo } => Some(repo),
            Request::Open { paths } => paths.first().map(|s| s.as_str()),
            _ => None,
        }
    }
}

/// The app's answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub data: Value,
}

impl Reply {
    pub fn ok(data: Value) -> Self {
        Reply {
            ok: true,
            error: None,
            data,
        }
    }

    pub fn err(e: impl Into<String>) -> Self {
        Reply {
            ok: false,
            error: Some(e.into()),
            data: Value::Null,
        }
    }
}

/// A parsed command line.
#[derive(Debug, PartialEq)]
pub enum Cli {
    Help,
    Version,
    /// `foxlayers open …` (the old way: a list of paths).
    Open(Vec<String>),
    Send {
        req: Request,
        json: bool,
    },
    Mcp,
}

/// Encode a request as the line sent after the token.
pub fn encode(req: &Request) -> String {
    format!(
        "@{}",
        serde_json::to_string(req).unwrap_or_else(|_| "{}".into())
    )
}

/// The request in a line from a client (`None` = not a command: an old-style path).
pub fn decode(line: &str) -> Option<Result<Request, String>> {
    let body = line.strip_prefix('@')?;
    Some(serde_json::from_str(body).map_err(|e| format!("bad request: {e}")))
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The repository around `path` (its work tree), or `path` itself.
fn repo_root(path: &Path) -> PathBuf {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    git2::Repository::discover(&abs)
        .ok()
        .and_then(|r| r.workdir().map(Path::to_path_buf))
        .map(|w| std::fs::canonicalize(&w).unwrap_or(w))
        .unwrap_or(abs)
}

/// `p` without `.` / `..` parts (no file system access).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// `--file f` (relative to the current folder, or absolute) as a path inside `root`, with `/`.
pub fn rel_file(root: &Path, cwd: &Path, f: &str) -> Result<String, String> {
    let p = Path::new(f);
    let abs = normalize(&if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    });
    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = abs
        .strip_prefix(root)
        .or_else(|_| abs.strip_prefix(&canon_root))
        .map(Path::to_path_buf)
        .or_else(|_| {
            // the current folder may be reached through a symlink (/tmp → /private/tmp)
            let canon_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
            let abs2 = normalize(&if p.is_absolute() {
                p.to_path_buf()
            } else {
                canon_cwd.join(p)
            });
            abs2.strip_prefix(&canon_root).map(Path::to_path_buf)
        })
        .map_err(|_| format!("{f} is not inside {}", root.display()))?;
    let s: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if s.is_empty() {
        return Err(format!("{f} is the repository itself, not a file"));
    }
    Ok(s.join("/"))
}

struct Args {
    positional: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

/// Split the arguments after a subcommand into positional ones and `--flag [value]`.
fn split(args: &[String], with_value: &[&str]) -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut flags = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(name) = a.strip_prefix("--") {
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (name, None),
            };
            if with_value.contains(&name) {
                let v = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .cloned()
                        .ok_or(format!("--{name} needs a value"))?,
                };
                flags.push((name.to_string(), Some(v)));
            } else if name == "json" {
                flags.push((name.to_string(), None));
            } else {
                return Err(format!("unknown option --{name}"));
            }
        } else if a == "-p" && with_value.contains(&"prompt") {
            let v = it.next().cloned().ok_or("-p needs a value")?;
            flags.push(("prompt".into(), Some(v)));
        } else {
            positional.push(a.clone());
        }
    }
    Ok(Args { positional, flags })
}

impl Args {
    fn get(&self, name: &str) -> Option<String> {
        self.flags
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.clone())
    }

    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == name)
    }

    /// The `[<repo>]` argument (at most one), as the repository's root folder.
    fn repo(&self, cwd: &Path) -> Result<PathBuf, String> {
        match self.positional.as_slice() {
            [] => Ok(repo_root(cwd)),
            [one] => Ok(repo_root(&cwd.join(one))),
            [_, extra, ..] => Err(format!("unexpected argument: {extra}")),
        }
    }
}

/// Parse a command line (without the program name). `Ok(None)` = not a command: start the GUI
/// with these arguments as folders, as `foxlayers <path>…` always did (also for options other
/// parts of FoxLayers handle themselves).
pub fn parse(args: &[String], cwd: &Path) -> Result<Option<Cli>, String> {
    let Some(first) = args.first() else {
        return Ok(None);
    };
    let rest = &args[1..];
    let s = |p: PathBuf| p.display().to_string();
    let cli = match first.as_str() {
        "-h" | "--help" | "help" => Cli::Help,
        "-V" | "--version" | "version" => Cli::Version,
        "mcp" => Cli::Mcp,
        "open" => {
            let paths: Vec<String> = if rest.is_empty() {
                vec![s(cwd.to_path_buf())]
            } else {
                rest.iter().map(|p| s(cwd.join(p))).collect()
            };
            Cli::Open(paths)
        }
        "status" => {
            let a = split(rest, &[])?;
            if let Some(x) = a.positional.first() {
                return Err(format!("unexpected argument: {x}"));
            }
            Cli::Send {
                req: Request::Status,
                json: a.has("json"),
            }
        }
        "diff" | "log" => {
            let a = split(rest, &["file"])?;
            let root = a.repo(cwd)?;
            let file = a
                .get("file")
                .map(|f| rel_file(&root, cwd, &f))
                .transpose()?;
            let repo = s(root);
            Cli::Send {
                req: if first == "diff" {
                    Request::Diff { repo, file }
                } else {
                    Request::Log { repo, file }
                },
                json: a.has("json"),
            }
        }
        "agent" => match rest.first().map(|x| x.as_str()) {
            Some("new") => {
                let a = split(&rest[1..], &["prompt", "agent", "model", "base"])?;
                let prompt = a.get("prompt").ok_or(
                    "agent new needs --prompt \"what to do\" (or --prompt - to read it from stdin)",
                )?;
                Cli::Send {
                    req: Request::AgentNew {
                        repo: s(a.repo(cwd)?),
                        prompt,
                        agent: a.get("agent"),
                        model: a.get("model"),
                        base: a.get("base"),
                    },
                    json: a.has("json"),
                }
            }
            Some("list") => {
                let a = split(&rest[1..], &[])?;
                Cli::Send {
                    req: Request::AgentList,
                    json: a.has("json"),
                }
            }
            Some(x) => {
                return Err(format!(
                    "unknown command: agent {x} (try agent new / agent list)"
                ))
            }
            None => return Err("agent needs a command: agent new / agent list".into()),
        },
        "pr" => match rest.first().map(|x| x.as_str()) {
            Some("new") => {
                let a = split(&rest[1..], &[])?;
                Cli::Send {
                    req: Request::PrNew {
                        repo: s(a.repo(cwd)?),
                    },
                    json: a.has("json"),
                }
            }
            Some(x) => return Err(format!("unknown command: pr {x} (try pr new)")),
            None => return Err("pr needs a command: pr new".into()),
        },
        _ => return Ok(None),
    };
    Ok(Some(cli))
}

// ---------------------------------------------------------------------------
// Running a command (client side)
// ---------------------------------------------------------------------------

/// What `main` should do.
pub enum Outcome {
    /// Done: exit with this code.
    Exit(i32),
    /// Start the window with these folders (no subcommand, or `open` with nobody listening).
    Gui(Vec<String>),
}

/// Called first thing in `main` (after askpass): handle a command line meant for the CLI.
pub fn main() -> Outcome {
    // Finder may pass a "-psn_…" process serial number to apps it launches.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    // releasing: the website's signed update feeds (update/tool.rs), never sent to the app
    if args.first().map(String::as_str) == Some("appcast") {
        return Outcome::Exit(crate::update::tool::run(&args[1..]));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match parse(&args, &cwd) {
        Ok(None) => Outcome::Gui(args),
        Ok(Some(cli)) => run(cli),
        Err(e) => {
            eprintln!("foxlayers: {e}\nRun `foxlayers --help` for usage.");
            Outcome::Exit(2)
        }
    }
}

fn run(cli: Cli) -> Outcome {
    match cli {
        Cli::Help => {
            println!(
                "FoxLayers {} — a fast Git client\n\n{USAGE}",
                crate::update::VERSION
            );
            Outcome::Exit(0)
        }
        Cli::Version => {
            println!("FoxLayers {}", crate::update::VERSION);
            Outcome::Exit(0)
        }
        // the old way: the running FoxLayers takes the folders, else this process becomes it
        Cli::Open(paths) => Outcome::Gui(paths),
        Cli::Mcp => Outcome::Exit(crate::cli::mcp::serve()),
        Cli::Send { mut req, json } => {
            if let Request::AgentNew { prompt, .. } = &mut req {
                if prompt == "-" {
                    let mut s = String::new();
                    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut s);
                    *prompt = s;
                }
            }
            match send(&req) {
                Ok(reply) if reply.ok => {
                    print_reply(&req, &reply, json);
                    Outcome::Exit(0)
                }
                Ok(reply) => {
                    if json {
                        println!("{}", serde_json::to_string(&reply).unwrap_or_default());
                    } else {
                        eprintln!(
                            "foxlayers: {}",
                            reply.error.unwrap_or_else(|| "failed".into())
                        );
                    }
                    Outcome::Exit(1)
                }
                Err(e) => {
                    eprintln!("foxlayers: {e}");
                    Outcome::Exit(1)
                }
            }
        }
    }
}

/// Send a request to the running FoxLayers, starting it first for commands that show something.
pub fn send(req: &Request) -> Result<Reply, String> {
    let lock = crate::instance::lock_path().ok_or("no app data folder")?;
    match crate::instance::request(&lock, &encode(req)) {
        Ok(line) => parse_reply(&line),
        Err(crate::instance::RequestError::NotRunning) if req.is_gui() => {
            start_app(req.repo())?;
            // wait until it listens
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(200));
                if let Ok(line) = crate::instance::request(&lock, &encode(&Request::Ping)) {
                    if parse_reply(&line).is_ok_and(|r| r.ok) {
                        let line = crate::instance::request(&lock, &encode(req))
                            .map_err(|e| e.to_string())?;
                        return parse_reply(&line);
                    }
                }
            }
            Err("FoxLayers was started but didn't answer in 20 s".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The running app's answer line.
pub fn parse_reply(line: &str) -> Result<Reply, String> {
    let line = line.trim();
    if line == "ok" {
        // an older FoxLayers took the line as a folder to open
        return Err(
            "the running FoxLayers is too old for this command — quit and start it again".into(),
        );
    }
    serde_json::from_str(line)
        .map_err(|e| format!("unexpected answer from FoxLayers ({e}): {line}"))
}

/// Start FoxLayers in the background (detached from this terminal), opening `repo`.
fn start_app(repo: Option<&str>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(exe);
    if let Some(r) = repo {
        c.arg(r);
    }
    c.env_remove("FOXGIT_NEW_INSTANCE")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    c.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start FoxLayers: {e}"))
}

fn print_reply(req: &Request, reply: &Reply, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&reply.data).unwrap_or_default()
        );
        return;
    }
    let text = format_reply(req, &reply.data);
    if !text.is_empty() {
        println!("{text}");
    }
}

/// Plain-text output of a successful command.
pub fn format_reply(req: &Request, data: &Value) -> String {
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    match req {
        Request::Status => {
            let Some(list) = data.as_array() else {
                return String::new();
            };
            if list.is_empty() {
                return "No open projects.".into();
            }
            let name_w = list
                .iter()
                .map(|p| str_of(p, "name").chars().count())
                .max()
                .unwrap_or(4)
                .max(4);
            let branch_w = list
                .iter()
                .map(|p| str_of(p, "branch").chars().count())
                .max()
                .unwrap_or(6)
                .max(6);
            let mut out = Vec::new();
            for p in list {
                let mut sync = String::new();
                if num(p, "ahead") > 0 {
                    sync.push_str(&format!("↑{} ", num(p, "ahead")));
                }
                if num(p, "behind") > 0 {
                    sync.push_str(&format!("↓{} ", num(p, "behind")));
                }
                let changes = match num(p, "changes") {
                    0 => "clean".to_string(),
                    n => format!("{n} change(s)"),
                };
                let active = if p.get("active").and_then(Value::as_bool).unwrap_or(false) {
                    "*"
                } else {
                    " "
                };
                out.push(format!(
                    "{active} {:name_w$}  {:branch_w$}  {:9} {:12} {}",
                    str_of(p, "name"),
                    str_of(p, "branch"),
                    sync.trim_end(),
                    changes,
                    str_of(p, "path"),
                ));
            }
            out.join("\n")
        }
        Request::AgentList => {
            let Some(list) = data.as_array() else {
                return String::new();
            };
            if list.is_empty() {
                return "No agent chats.".into();
            }
            list.iter()
                .map(|t| {
                    let ch = t.get("changes");
                    let files = ch.map(|c| num(c, "files")).unwrap_or(0);
                    format!(
                        "#{:<4} {:8} {:12} {}  ({} · {} · {files} file(s))",
                        num(t, "id"),
                        str_of(t, "status"),
                        str_of(t, "agent"),
                        str_of(t, "title"),
                        str_of(t, "repo_name"),
                        str_of(t, "branch"),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Request::AgentNew { .. } => format!(
            "Started agent chat #{} ({}) on {} in {}",
            num(data, "id"),
            str_of(data, "agent"),
            str_of(data, "branch"),
            str_of(data, "worktree"),
        ),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Server side: requests waiting for the app
// ---------------------------------------------------------------------------

/// A request the app has to answer (`take_pending` in its `logic()`).
pub struct Pending {
    pub req: Request,
    reply: Sender<Reply>,
}

impl Pending {
    pub fn answer(self, r: Reply) {
        let _ = self.reply.send(r);
    }
}

static QUEUE: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// Requests that arrived since the last call (the app answers each one).
pub fn take_pending() -> Vec<Pending> {
    QUEUE
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// Answer one command line from a client (on the listener's thread): hand it to the app and
/// wait for its answer. Returns the reply line.
pub fn answer(body: Result<Request, String>) -> String {
    let reply = match body {
        Err(e) => Reply::err(e),
        Ok(Request::Ping) => Reply::ok(json!({ "version": crate::update::VERSION })),
        Ok(req) => {
            let (tx, rx) = channel();
            if let Ok(mut q) = QUEUE.lock() {
                q.push(Pending { req, reply: tx });
            }
            if let Some(ctx) = crate::instance::CTX.get() {
                ctx.request_repaint();
            }
            rx.recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| Reply::err("FoxLayers didn't answer in time"))
        }
    };
    serde_json::to_string(&reply).unwrap_or_else(|_| r#"{"ok":false,"error":"encoding"}"#.into())
}

// ---------------------------------------------------------------------------
// Settings → Command-line tool
// ---------------------------------------------------------------------------

/// Folders the tool can be linked into (macOS / Linux).
pub fn install_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join(".local/bin"));
    }
    v.push(PathBuf::from("/usr/local/bin"));
    v
}

/// Link `exe` as `<dir>/foxlayers`, and as `<dir>/foxgit` (the name before the rename, so older
/// scripts keep working). An old link is replaced; anything else in the way is not.
pub fn install_link(exe: &Path, dir: &Path) -> Result<PathBuf, String> {
    let target = link_one(exe, dir, "foxlayers")?;
    // the alias is best effort: a real file called foxgit stays where it is
    let _ = link_one(exe, dir, "foxgit");
    Ok(target)
}

fn link_one(exe: &Path, dir: &Path, name: &str) -> Result<PathBuf, String> {
    let target = dir.join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if !meta.file_type().is_symlink() {
            return Err(format!(
                "{} exists and isn't a link — remove it first",
                target.display()
            ));
        }
        std::fs::remove_file(&target).map_err(|e| not_writable(dir, e))?;
    }
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| not_writable(dir, e))?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(exe, &target).map_err(|e| not_writable(dir, e))?;
        Ok(target)
    }
    #[cfg(not(unix))]
    {
        let _ = exe;
        Err("Linking is for macOS and Linux".into())
    }
}

fn not_writable(dir: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "{} isn't writable for you — pick ~/.local/bin, or run: sudo ln -sf '{}' '{}'",
            dir.display(),
            std::env::current_exe().unwrap_or_default().display(),
            dir.join("foxlayers").display()
        )
    } else {
        format!("{}: {e}", dir.display())
    }
}

/// `dir` with the home folder written as `~`.
fn tilde(dir: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if dir.starts_with(&home) => {
            format!("~/{}", dir.strip_prefix(&home).unwrap_or(dir).display())
        }
        _ => dir.display().to_string(),
    }
}

/// Is `dir` on the login shell's PATH?
fn on_path(dir: &Path) -> bool {
    let path = crate::shellenv::path()
        .map(String::from)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let sep = if cfg!(windows) { ';' } else { ':' };
    path.split(sep).any(|d| Path::new(d) == dir)
}

/// Settings → Command-line tool. `note` keeps the last result between frames.
pub fn settings_ui(ui: &mut eframe::egui::Ui) {
    use eframe::egui::{self, RichText};
    let p = crate::theme::pal(ui);
    let id = egui::Id::unique("cli_install_note");
    let mut note: Option<(String, bool)> = ui.data(|d| d.get_temp(id)).flatten();
    let exe = std::env::current_exe().unwrap_or_default();
    let found = crate::desktop::which("foxlayers");
    let ours = found
        .as_ref()
        .and_then(|f| std::fs::canonicalize(f).ok())
        .zip(std::fs::canonicalize(&exe).ok())
        .is_some_and(|(a, b)| a == b);
    ui.label(
        RichText::new(match (&found, ours) {
            (Some(f), true) => format!("✔ `foxlayers` is installed ({})", f.display()),
            (Some(f), false) => format!("`foxlayers` on your PATH is another copy: {}", f.display()),
            (None, _) => "Drive FoxLayers from a terminal or a script: foxlayers status · foxlayers diff · foxlayers agent new --prompt … (see foxlayers --help)".into(),
        })
        .small()
        .color(if ours { p.green } else { p.subtext }),
    );
    if cfg!(windows) {
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        ui.label(
            RichText::new(format!(
                "Add this folder to your PATH (Settings → System → About → Advanced system settings → Environment Variables):\n{}",
                dir.display()
            ))
            .small(),
        );
        if ui.small_button("Copy folder").clicked() {
            ui.ctx().copy_text(dir.display().to_string());
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            for dir in install_dirs() {
                let label = format!("Install in {}", tilde(&dir));
                if ui.button(label).clicked() {
                    note = Some(match install_link(&exe, &dir) {
                        Ok(t) if on_path(&dir) => (format!("Linked {} — try `foxlayers --help` in a new terminal", t.display()), true),
                        Ok(t) => (
                            format!(
                                "Linked {} — but {} isn't on your PATH: add `export PATH=\"{}:$PATH\"` to your shell profile",
                                t.display(),
                                dir.display(),
                                dir.display()
                            ),
                            true,
                        ),
                        Err(e) => (e, false),
                    });
                }
            }
        });
    }
    if let Some((text, ok)) = &note {
        ui.label(
            RichText::new(text)
                .small()
                .color(if *ok { p.green } else { p.red }),
        );
    }
    ui.data_mut(|d| d.insert_temp(id, note));
}

pub mod mcp {
    //! `foxlayers mcp`: a minimal Model Context Protocol server on stdio (JSON-RPC 2.0, one message
    //! per line) exposing the CLI's operations as tools, so an AI agent can drive FoxLayers.

    use super::{send, Request};
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    /// The tools: (name, description, input schema).
    pub fn tools() -> Value {
        let repo = json!({"type": "string", "description": "Repository folder (absolute path)"});
        let file = json!({"type": "string", "description": "File path inside the repository"});
        json!([
            {"name": "status", "description": "Open projects in FoxLayers: branch, ahead/behind, number of changes", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "agent_list", "description": "FoxLayers's agent chats of every repository (status, branch, changes, cost)", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "agent_new", "description": "Start an agent chat in FoxLayers on a repository (its own worktree and branch)", "inputSchema": {"type": "object", "properties": {
                "repo": repo, "prompt": {"type": "string"}, "agent": {"type": "string", "description": "claude, codex or hermes"},
                "model": {"type": "string"}, "base": {"type": "string", "description": "Branch to start from"}}, "required": ["repo", "prompt"]}},
            {"name": "show_diff", "description": "Show the Changes view of a repository in FoxLayers, optionally focused on a file", "inputSchema": {"type": "object", "properties": {"repo": repo, "file": file}, "required": ["repo"]}},
            {"name": "show_log", "description": "Show the History of a repository in FoxLayers, or the history of one file", "inputSchema": {"type": "object", "properties": {"repo": repo, "file": file}, "required": ["repo"]}},
            {"name": "new_pr", "description": "Open FoxLayers's New pull request form for the repository's current branch", "inputSchema": {"type": "object", "properties": {"repo": repo}, "required": ["repo"]}},
            {"name": "open", "description": "Open folders as tabs in FoxLayers", "inputSchema": {"type": "object", "properties": {"paths": {"type": "array", "items": {"type": "string"}}}, "required": ["paths"]}}
        ])
    }

    /// The request for a tool call.
    pub fn tool_request(name: &str, args: &Value) -> Result<Request, String> {
        let s = |k: &str| args.get(k).and_then(Value::as_str).map(String::from);
        let need = |k: &str| s(k).ok_or(format!("missing argument: {k}"));
        Ok(match name {
            "status" => Request::Status,
            "agent_list" => Request::AgentList,
            "agent_new" => Request::AgentNew {
                repo: need("repo")?,
                prompt: need("prompt")?,
                agent: s("agent"),
                model: s("model"),
                base: s("base"),
            },
            "show_diff" => Request::Diff {
                repo: need("repo")?,
                file: s("file"),
            },
            "show_log" => Request::Log {
                repo: need("repo")?,
                file: s("file"),
            },
            "new_pr" => Request::PrNew {
                repo: need("repo")?,
            },
            "open" => Request::Open {
                paths: args
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            other => return Err(format!("unknown tool: {other}")),
        })
    }

    /// The answer to one JSON-RPC message (`None` for notifications).
    pub fn handle(
        msg: &Value,
        call: &dyn Fn(&Request) -> Result<super::Reply, String>,
    ) -> Option<Value> {
        let id = msg.get("id")?.clone();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let result = match method {
            "initialize" => json!({
                "protocolVersion": msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "foxlayers", "version": crate::update::VERSION}
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = msg
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args = msg
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or(json!({}));
                let (text, is_error) = match tool_request(name, &args).and_then(|r| call(&r)) {
                    Ok(reply) if reply.ok => (
                        serde_json::to_string_pretty(&reply.data).unwrap_or_default(),
                        false,
                    ),
                    Ok(reply) => (reply.error.unwrap_or_else(|| "failed".into()), true),
                    Err(e) => (e, true),
                };
                json!({"content": [{"type": "text", "text": text}], "isError": is_error})
            }
            _ => {
                return Some(
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {method}")}}),
                );
            }
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    /// Serve on stdin / stdout until stdin closes.
    pub fn serve() -> i32 {
        let stdin = std::io::stdin();
        let mut out = std::io::stdout();
        for line in stdin.lock().lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => handle(&msg, &|r| send(r)),
                Err(e) => Some(
                    json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}}),
                ),
            };
            if let Some(r) = reply {
                let _ = writeln!(out, "{r}");
                let _ = out.flush();
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        git2::Repository::init(t.path()).unwrap();
        std::fs::create_dir_all(t.path().join("src/deep")).unwrap();
        t
    }

    #[test]
    fn plain_paths_and_unknown_options_still_open_the_window() {
        let cwd = Path::new("/");
        assert_eq!(parse(&[], cwd), Ok(None));
        assert_eq!(parse(&args(&["/some/repo"]), cwd), Ok(None));
        assert_eq!(parse(&args(&["--agent-hook", "x"]), cwd), Ok(None));
        assert_eq!(parse(&args(&["--help"]), cwd), Ok(Some(Cli::Help)));
        assert_eq!(parse(&args(&["-V"]), cwd), Ok(Some(Cli::Version)));
        assert_eq!(parse(&args(&["mcp"]), cwd), Ok(Some(Cli::Mcp)));
        assert_eq!(
            parse(&args(&["open", "a", "b"]), Path::new("/w")),
            Ok(Some(Cli::Open(vec!["/w/a".into(), "/w/b".into()])))
        );
    }

    #[test]
    fn parses_commands_with_the_repository_of_the_current_folder() {
        let t = repo();
        let root = std::fs::canonicalize(t.path()).unwrap();
        let deep = t.path().join("src/deep");
        let r = |a: &[&str]| parse(&args(a), &deep).unwrap().unwrap();
        let root_s = root.display().to_string();
        assert_eq!(
            r(&["status", "--json"]),
            Cli::Send {
                req: Request::Status,
                json: true
            }
        );
        assert_eq!(
            r(&["diff", "--file", "x.rs"]),
            Cli::Send {
                req: Request::Diff {
                    repo: root_s.clone(),
                    file: Some("src/deep/x.rs".into())
                },
                json: false
            }
        );
        assert_eq!(
            r(&["log", "--file=../../README.md"]),
            Cli::Send {
                req: Request::Log {
                    repo: root_s.clone(),
                    file: Some("README.md".into())
                },
                json: false
            }
        );
        assert_eq!(
            r(&[
                "agent",
                "new",
                "-p",
                "fix the bug",
                "--agent",
                "codex",
                "--base",
                "main"
            ]),
            Cli::Send {
                req: Request::AgentNew {
                    repo: root_s.clone(),
                    prompt: "fix the bug".into(),
                    agent: Some("codex".into()),
                    model: None,
                    base: Some("main".into()),
                },
                json: false
            }
        );
        // an explicit repository argument
        let other = parse(
            &args(&["pr", "new", t.path().to_str().unwrap()]),
            Path::new("/"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            other,
            Cli::Send {
                req: Request::PrNew {
                    repo: root_s.clone()
                },
                json: false
            }
        );
        assert_eq!(
            r(&["agent", "list", "--json"]),
            Cli::Send {
                req: Request::AgentList,
                json: true
            }
        );
        // mistakes
        for bad in [
            &["agent", "new"][..],
            &["agent", "make"],
            &["agent"],
            &["pr"],
            &["diff", "--nope"],
            &["diff", "--file"],
            &["status", "extra"],
            &["diff", "a", "b"],
            &["log", "--file", "/elsewhere/x"],
        ] {
            assert!(
                parse(&args(bad), &deep).is_err(),
                "{bad:?} should be an error"
            );
        }
    }

    #[test]
    fn rel_file_handles_dots_and_absolute_paths() {
        let root = Path::new("/r");
        assert_eq!(
            rel_file(root, Path::new("/r/a/b"), "../c.txt").unwrap(),
            "a/c.txt"
        );
        assert_eq!(
            rel_file(root, Path::new("/x"), "/r/d/e.rs").unwrap(),
            "d/e.rs"
        );
        assert_eq!(
            rel_file(root, Path::new("/r"), "./ไทย file.md").unwrap(),
            "ไทย file.md"
        );
        assert!(rel_file(root, Path::new("/r"), ".").is_err());
        assert!(rel_file(root, Path::new("/r"), "../out").is_err());
    }

    #[test]
    fn requests_and_replies_round_trip() {
        let reqs = [
            Request::Ping,
            Request::Status,
            Request::AgentList,
            Request::Open {
                paths: vec!["/a b".into()],
            },
            Request::Diff {
                repo: "/r".into(),
                file: Some("ไทย.txt".into()),
            },
            Request::Log {
                repo: "/r".into(),
                file: None,
            },
            Request::PrNew { repo: "/r".into() },
            Request::AgentNew {
                repo: "/r".into(),
                prompt: "line 1\nline 2 \"quoted\"".into(),
                agent: None,
                model: Some("opus".into()),
                base: None,
            },
        ];
        for r in reqs {
            let line = encode(&r);
            assert!(line.starts_with('@') && !line.contains('\n'), "{line}");
            assert_eq!(decode(&line), Some(Ok(r)));
        }
        assert_eq!(decode("/an/old/style/path"), None, "paths are not commands");
        assert!(matches!(decode("@{\"cmd\":\"nope\"}"), Some(Err(_))));
        assert_eq!(encode(&Request::Status), r#"@{"cmd":"status"}"#);
        // replies
        let ok = Reply::ok(json!([1, 2]));
        let line = serde_json::to_string(&ok).unwrap();
        assert_eq!(parse_reply(&line).unwrap(), ok);
        let bad = parse_reply(r#"{"ok":false,"error":"no such repo"}"#).unwrap();
        assert_eq!(bad.error.as_deref(), Some("no such repo"));
        assert!(parse_reply("ok").unwrap_err().contains("too old"));
        assert!(parse_reply("garbage").is_err());
        assert!(Request::AgentNew {
            repo: String::new(),
            prompt: String::new(),
            agent: None,
            model: None,
            base: None
        }
        .is_gui());
        assert!(!Request::Status.is_gui());
    }

    #[test]
    fn text_output() {
        let status = json!([
            {"name": "shop-api", "branch": "main", "ahead": 2, "behind": 0, "changes": 3, "path": "/r/shop", "active": true},
            {"name": "web", "branch": "feature/x", "ahead": 0, "behind": 1, "changes": 0, "path": "/r/web", "active": false}
        ]);
        let text = format_reply(&Request::Status, &status);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].starts_with("* shop-api")
                && lines[0].contains("↑2")
                && lines[0].contains("3 change(s)"),
            "{text}"
        );
        assert!(
            lines[1].contains("feature/x") && lines[1].contains("↓1") && lines[1].contains("clean"),
            "{text}"
        );
        assert_eq!(
            format_reply(&Request::Status, &json!([])),
            "No open projects."
        );
        let list = json!([{"id": 4, "status": "idle", "agent": "Claude Code", "title": "Fix it", "repo_name": "shop", "branch": "agent/fix-it", "changes": {"files": 2, "commits": 0}}]);
        let text = format_reply(&Request::AgentList, &list);
        assert!(
            text.starts_with("#4") && text.contains("Fix it") && text.contains("2 file(s)"),
            "{text}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn installs_a_link_and_never_overwrites_a_real_file() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("FoxLayers");
        std::fs::write(&exe, "bin").unwrap();
        let dir = t.path().join("bin");
        let link = install_link(&exe, &dir).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), exe);
        // again: the old link is replaced
        assert!(install_link(&exe, &dir).is_ok());
        // a real file in the way stays
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "mine").unwrap();
        assert!(install_link(&exe, &dir)
            .unwrap_err()
            .contains("isn't a link"));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "mine");
    }

    #[test]
    fn mcp_lists_and_calls_tools() {
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
        let call = |r: &Request| -> Result<Reply, String> {
            match r {
                Request::Status => Ok(Reply::ok(json!([{"name": "shop"}]))),
                _ => Ok(Reply::err("not here")),
            }
        };
        let r = mcp::handle(&init, &call).unwrap();
        assert_eq!(r["result"]["serverInfo"]["name"], "foxlayers");
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert!(mcp::handle(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            &call
        )
        .is_none());
        let list = mcp::handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            &call,
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"agent_new") && names.contains(&"status"));
        let st = mcp::handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "status", "arguments": {}}}), &call).unwrap();
        assert_eq!(st["result"]["isError"], false);
        assert!(st["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("shop"));
        let bad = mcp::handle(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "agent_new", "arguments": {"repo": "/r"}}}), &call).unwrap();
        assert_eq!(bad["result"]["isError"], true, "missing prompt");
        let err =
            mcp::handle(&json!({"jsonrpc": "2.0", "id": 5, "method": "nope"}), &call).unwrap();
        assert_eq!(err["error"]["code"], -32601);
        assert_eq!(
            mcp::tool_request("show_diff", &json!({"repo": "/r", "file": "a"})).unwrap(),
            Request::Diff {
                repo: "/r".into(),
                file: Some("a".into())
            }
        );
    }
}
