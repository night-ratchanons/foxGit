//! Custom agents (Settings → Custom agents): any command-line agent, described by a chat
//! command template, a terminal command, its output format and extra environment variables.
//! They show up wherever an agent can be picked (`AgentKind::Custom(id)`).
//!
//! Templates are split like a shell line (quotes, backslashes) but never run through a shell:
//! `{prompt}`, `{model}`, `{session}` and `{cwd}` are replaced inside the words, so a prompt
//! is always one argument whatever it contains. A group in brackets — `[--model {model}]` — is
//! left out when a placeholder in it is empty. Without `{prompt}` the prompt goes to stdin.

use super::RunOpts;
use eframe::egui;
use egui::RichText;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, RwLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    /// Claude Code's `--output-format stream-json` (many CLIs copy it).
    #[default]
    Claude,
    /// Other JSON lines: text, tool calls and results are picked out by usual field names.
    Generic,
    /// Plain text: every line is the agent's words.
    Text,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Claude, Format::Generic, Format::Text];

    pub fn label(self) -> &'static str {
        match self {
            Format::Claude => "Claude-compatible stream-json",
            Format::Generic => "Other JSON lines",
            Format::Text => "Plain text",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomAgent {
    pub id: u16,
    pub name: String,
    /// One headless turn, e.g. `mycli -p --output-format stream-json [--resume {session}] {prompt}`.
    #[serde(default)]
    pub chat: String,
    /// Its own interface in a terminal, e.g. `mycli [--resume {session}]`.
    #[serde(default)]
    pub terminal: String,
    #[serde(default)]
    pub format: Format,
    /// `KEY=value`, one per line.
    #[serde(default)]
    pub env: String,
}

static LIST: RwLock<Vec<CustomAgent>> = RwLock::new(Vec::new());

/// Tests that change the (global) list take this first.
#[cfg(test)]
pub static TEST_LOCK: Mutex<()> = Mutex::new(());

/// The custom agents from Settings (called at start and when they change).
pub fn set(list: Vec<CustomAgent>) {
    if let Ok(mut l) = LIST.write() {
        *l = list;
    }
}

pub fn list() -> Vec<CustomAgent> {
    LIST.read().map(|l| l.clone()).unwrap_or_default()
}

pub fn get(id: u16) -> Option<CustomAgent> {
    LIST.read()
        .ok()
        .and_then(|l| l.iter().find(|c| c.id == id).cloned())
}

pub fn ids() -> Vec<u16> {
    LIST.read()
        .map(|l| l.iter().map(|c| c.id).collect())
        .unwrap_or_default()
}

/// Names live as long as the program (`AgentKind::name` returns `&'static str`); each
/// distinct name is kept once.
fn intern(s: &str) -> &'static str {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut g = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = g.iter().find(|n| **n == s) {
        return n;
    }
    let n: &'static str = Box::leak(s.to_string().into_boxed_str());
    g.push(n);
    n
}

pub fn name(id: u16) -> &'static str {
    match get(id) {
        Some(c) if !c.name.trim().is_empty() => intern(c.name.trim()),
        Some(_) => "Custom agent",
        None => "Custom agent (removed)",
    }
}

/// The program of a custom agent, found on the login PATH (or an absolute path).
pub fn find(id: u16) -> Option<PathBuf> {
    get(id)?.program().and_then(|p| resolve(&p))
}

fn resolve(prog: &str) -> Option<PathBuf> {
    if prog.contains('/') || prog.contains('\\') {
        let p = PathBuf::from(shellexpand_home(prog));
        p.is_file().then_some(p)
    } else {
        crate::desktop::which(prog)
    }
}

fn shellexpand_home(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => std::env::var("HOME")
            .map(|h| format!("{h}/{rest}"))
            .unwrap_or_else(|_| p.to_string()),
        None => p.to_string(),
    }
}

/// What the placeholders stand for in one run.
#[derive(Default)]
pub struct Vars<'a> {
    pub prompt: &'a str,
    pub model: &'a str,
    pub session: &'a str,
    pub cwd: &'a str,
}

const KEYS: [&str; 4] = ["{prompt}", "{model}", "{session}", "{cwd}"];

/// Replace the placeholders of one word in a single pass (a prompt that contains "{model}"
/// stays as it is). Also says whether a placeholder in it was empty.
fn fill(word: &str, v: &Vars) -> (String, bool) {
    let vals = [v.prompt, v.model, v.session, v.cwd];
    let mut out = String::new();
    let mut empty = false;
    let mut rest = word;
    'scan: while let Some(ch) = rest.chars().next() {
        for (k, val) in KEYS.iter().zip(vals) {
            if let Some(r) = rest.strip_prefix(k) {
                out.push_str(val);
                empty |= val.is_empty();
                rest = r;
                continue 'scan;
            }
        }
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    (out, empty)
}

/// Template → arguments (the program first).
pub fn expand(template: &str, v: &Vars) -> Result<Vec<String>, String> {
    let words = crate::git::split_args(template)?;
    let mut out = Vec::new();
    let mut group: Option<(Vec<String>, bool)> = None;
    for w in words {
        let opens = group.is_none() && w.starts_with('[');
        let body = if opens { &w[1..] } else { w.as_str() };
        let closes = (opens || group.is_some()) && body.ends_with(']');
        let body = if closes {
            &body[..body.len() - 1]
        } else {
            body
        };
        let (text, empty) = fill(body, v);
        if opens || group.is_some() {
            let g = group.get_or_insert_with(|| (Vec::new(), false));
            g.1 |= empty;
            if !body.is_empty() {
                g.0.push(text);
            }
            if closes {
                if let Some((ws, skip)) = group.take() {
                    if !skip {
                        out.extend(ws);
                    }
                }
            }
        } else if empty && KEYS.contains(&body) {
            // a lone empty placeholder is left out ("{session}" before the first turn)
        } else {
            out.push(text);
        }
    }
    if group.is_some() {
        return Err("A [ group isn't closed with ]".into());
    }
    if out.is_empty() {
        return Err("The command is empty".into());
    }
    Ok(out)
}

impl CustomAgent {
    /// The program: the first word of the chat command (or of the terminal command).
    pub fn program(&self) -> Option<String> {
        let t = if self.chat.trim().is_empty() {
            &self.terminal
        } else {
            &self.chat
        };
        crate::git::split_args(t)
            .ok()?
            .into_iter()
            .next()
            .filter(|p| !p.starts_with('['))
    }

    pub fn env_pairs(&self) -> Vec<(String, String)> {
        self.env
            .lines()
            .filter_map(|l| {
                let (k, v) = l.trim().split_once('=')?;
                let k = k.trim().trim_start_matches("export ").trim();
                (!k.is_empty() && !k.starts_with('#'))
                    .then(|| (k.to_string(), shellexpand_home(v.trim())))
            })
            .collect()
    }

    /// One headless turn.
    pub(super) fn command(
        &self,
        exe: &Path,
        prompt: &str,
        cwd: &Path,
        resume: Option<&str>,
        o: &RunOpts,
    ) -> (Command, Option<String>) {
        let cwd_s = cwd.display().to_string();
        let vars = Vars {
            prompt,
            model: &o.model,
            session: resume.unwrap_or(""),
            cwd: &cwd_s,
        };
        let mut c = Command::new(exe);
        match expand(&self.chat, &vars) {
            Ok(argv) => {
                c.args(&argv[1..]);
            }
            // a broken template: run the program alone, the error shows in the chat
            Err(e) => {
                c.env("FOXGIT_TEMPLATE_ERROR", e);
            }
        }
        c.envs(self.env_pairs());
        let stdin = (!self.chat.contains("{prompt}")).then(|| prompt.to_string());
        (c, stdin)
    }

    /// The terminal command line (shell-quoted), with the extra variables in front.
    pub fn terminal_line(
        &self,
        exe: &Path,
        resume: Option<&str>,
        first: Option<&str>,
        o: &RunOpts,
    ) -> String {
        let quote = super::shell_quote;
        let template = if self.terminal.trim().is_empty() {
            self.program().unwrap_or_default()
        } else {
            self.terminal.clone()
        };
        let vars = Vars {
            prompt: first.unwrap_or(""),
            model: &o.model,
            session: resume.unwrap_or(""),
            cwd: "",
        };
        let mut argv = expand(&template, &vars).unwrap_or_else(|_| vec![String::new()]);
        argv[0] = exe.to_string_lossy().to_string();
        let mut line = String::new();
        if cfg!(unix) {
            for (k, v) in self.env_pairs() {
                line.push_str(&format!("{k}={} ", quote(&v)));
            }
        }
        line.push_str(&argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" "));
        line
    }
}

/// Whether the program of a custom agent is there: (text, ok).
fn check(c: &CustomAgent) -> (String, Option<bool>) {
    if c.chat.trim().is_empty() {
        return ("Set the chat command".into(), None);
    }
    if let Err(e) = expand(
        &c.chat,
        &Vars {
            prompt: "x",
            ..Default::default()
        },
    ) {
        return (format!("⚠ {e}"), Some(false));
    }
    match c.program() {
        None => ("Set the chat command".into(), None),
        Some(prog) => match resolve(&prog) {
            Some(path) => (format!("✔ {}", path.display()), Some(true)),
            None => (format!("⚠ {prog} isn't on your PATH"), Some(false)),
        },
    }
}

fn editing_id() -> egui::Id {
    egui::Id::unique("foxgit_custom_agent_editing")
}

/// Settings → Custom agents: one row per agent (Edit opens its editor window), Add.
/// Returns true when the list changed.
pub fn settings_ui(ui: &mut egui::Ui) -> bool {
    let p = crate::theme::pal(ui);
    ui.add_space(8.0);
    ui.label(
        RichText::new("CUSTOM AGENTS")
            .small()
            .strong()
            .color(p.faint),
    );
    ui.add_space(2.0);
    ui.label(
        RichText::new("Any other command-line agent — picked like the built-in ones in New chat, Retry and Review.")
            .small()
            .color(p.faint),
    );
    let mut list = list();
    let before = list.clone();
    let ctx = ui.ctx().clone();
    let mut editing: Option<u16> = ctx.data(|d| d.get_temp(editing_id())).flatten();
    let mut remove = None;
    for (i, c) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(name_or_default(c))
                    .strong()
                    .color(p.text_strong),
            );
            ui.label(RichText::new(c.format.label()).small().color(p.subtext));
            let (text, ok) = check(c);
            let color = match ok {
                Some(true) => p.green,
                Some(false) => p.yellow,
                None => p.faint,
            };
            ui.add(egui::Label::new(RichText::new(text).small().color(color)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
                if ui.small_button("Edit…").clicked() {
                    editing = Some(c.id);
                }
            });
        });
    }
    if let Some(i) = remove {
        if editing == Some(list[i].id) {
            editing = None;
        }
        list.remove(i);
    }
    if ui.button("✚ Add custom agent…").clicked() {
        let id = list.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        list.push(CustomAgent {
            id,
            name: format!("Custom agent {id}"),
            ..Default::default()
        });
        editing = Some(id);
    }
    // the editor of one agent
    if let Some(id) = editing {
        if let Some(c) = list.iter_mut().find(|c| c.id == id) {
            if !editor(&ctx, c) {
                editing = None;
            }
        } else {
            editing = None;
        }
    }
    ctx.data_mut(|d| d.insert_temp(editing_id(), editing));
    let changed = list != before;
    if changed {
        set(list);
    }
    changed
}

fn name_or_default(c: &CustomAgent) -> String {
    if c.name.trim().is_empty() {
        "Custom agent".into()
    } else {
        c.name.trim().to_string()
    }
}

/// The editor window. Returns false once it's closed.
fn editor(ctx: &egui::Context, c: &mut CustomAgent) -> bool {
    let mut open = true;
    let mut done = false;
    egui::Window::new(format!("Custom agent · {}", name_or_default(c)))
        .id(egui::Id::unique(("foxgit_custom_agent_editor", c.id)))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(560.0)
        .default_pos(ctx.content_rect().center_top() + egui::vec2(-280.0, 120.0))
        .show(ctx, |ui| {
            let p = crate::theme::pal(ui);
            egui::Grid::new(("custom_grid", c.id))
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(420.0));
                    ui.end_row();
                    ui.label("Output");
                    egui::ComboBox::from_id_salt(("custom_fmt", c.id))
                        .selected_text(c.format.label())
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for f in Format::ALL {
                                ui.selectable_value(&mut c.format, f, f.label());
                            }
                        });
                    ui.end_row();
                    ui.label("Chat command");
                    ui.add(
                        egui::TextEdit::multiline(&mut c.chat)
                            .hint_text("mycli -p --output-format stream-json [--model {model}] [--resume {session}] {prompt}")
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(2)
                            .desired_width(420.0),
                    )
                    .on_hover_text("One turn, run headless in the agent's copy of the repository");
                    ui.end_row();
                    ui.label("Terminal command");
                    ui.add(
                        egui::TextEdit::singleline(&mut c.terminal)
                            .hint_text("mycli [--resume {session}] [{prompt}]")
                            .font(egui::TextStyle::Monospace)
                            .desired_width(420.0),
                    )
                    .on_hover_text("Its own interface in the Terminal tab (empty = the program alone)");
                    ui.end_row();
                    ui.label("Environment");
                    ui.add(
                        egui::TextEdit::multiline(&mut c.env)
                            .hint_text("KEY=value, one per line")
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(2)
                            .desired_width(420.0),
                    );
                    ui.end_row();
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Placeholders: {prompt} {model} {session} {cwd}. A [ … ] group is left out when a placeholder in it is empty. Without {prompt} the prompt goes to stdin. Nothing goes through a shell.")
                    .small()
                    .color(p.faint),
            );
            let (text, ok) = check(c);
            ui.label(RichText::new(text).small().color(match ok {
                Some(true) => p.green,
                Some(false) => p.yellow,
                None => p.faint,
            }));
            if let Ok(argv) = expand(
                &c.chat,
                &Vars {
                    prompt: "Fix the login bug",
                    model: "",
                    session: "",
                    cwd: "/path/to/copy",
                },
            ) {
                let line = argv.iter().map(|a| super::shell_quote(a)).collect::<Vec<_>>().join(" ");
                ui.label(RichText::new(format!("First turn: {line}")).small().monospace().color(p.subtext));
            }
            ui.add_space(6.0);
            if crate::theme::primary_button(ui, "Done", true).clicked() {
                done = true;
            }
        });
    open && !done
}

/// Dev only (`FOXGIT_DEMO=customagent`): a sample custom agent, its editor open.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context) {
    set(vec![CustomAgent {
        id: 1,
        name: "Pi".into(),
        chat: "pi -p --output-format stream-json [--model {model}] [--resume {session}] {prompt}"
            .into(),
        terminal: "pi [--resume {session}] [{prompt}]".into(),
        format: Format::Claude,
        env: "PI_HOME=~/.pi-work".into(),
    }]);
    ctx.data_mut(|d| d.insert_temp(editing_id(), Some(1u16)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v<'a>(prompt: &'a str, model: &'a str, session: &'a str) -> Vars<'a> {
        Vars {
            prompt,
            model,
            session,
            cwd: "/w x",
        }
    }

    #[test]
    fn templates_expand_with_optional_groups() {
        let t = "mycli -p --json [--model {model}] [--resume {session}] --cwd={cwd} {prompt}";
        assert_eq!(
            expand(t, &v("fix it's \"bug\" $HOME", "", "")).unwrap(),
            [
                "mycli",
                "-p",
                "--json",
                "--cwd=/w x",
                "fix it's \"bug\" $HOME"
            ]
        );
        assert_eq!(
            expand(t, &v("hi", "opus", "s1")).unwrap(),
            [
                "mycli",
                "-p",
                "--json",
                "--model",
                "opus",
                "--resume",
                "s1",
                "--cwd=/w x",
                "hi"
            ]
        );
        // a one-word group, quoting, a lone placeholder
        assert_eq!(
            expand(
                "'/opt/my agent/bin' [--m={model}] {session}",
                &v("", "", "")
            )
            .unwrap(),
            ["/opt/my agent/bin"]
        );
        // placeholders inside the prompt itself are not expanded
        assert_eq!(
            expand("a {prompt}", &v("use {model} {cwd}", "opus", "")).unwrap(),
            ["a", "use {model} {cwd}"]
        );
        assert!(expand("x [--model {model}", &v("", "", "")).is_err());
        assert!(expand("", &v("", "", "")).is_err());
    }

    #[test]
    fn commands_and_terminal_lines() {
        let c = CustomAgent {
            id: 7,
            name: "Mine".into(),
            chat: "mine run --json [--resume {session}] {prompt}".into(),
            terminal: "mine [--resume {session}] [{prompt}]".into(),
            format: Format::Claude,
            env: "MINE_HOME=/tmp/m\n# comment\nexport TOKEN = a b\n".into(),
        };
        assert_eq!(c.program().as_deref(), Some("mine"));
        assert_eq!(
            c.env_pairs(),
            [
                ("MINE_HOME".to_string(), "/tmp/m".to_string()),
                ("TOKEN".to_string(), "a b".to_string())
            ]
        );
        let o = RunOpts::default();
        let (cmd, stdin) = c.command(
            Path::new("/bin/mine"),
            "do it; rm -rf /",
            Path::new("/w"),
            Some("s9"),
            &o,
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args, ["run", "--json", "--resume", "s9", "do it; rm -rf /"]);
        assert!(stdin.is_none());
        assert!(cmd.get_envs().any(|(k, _)| k == "MINE_HOME"));
        // no {prompt}: stdin
        let s = CustomAgent {
            chat: "mine run".into(),
            ..c.clone()
        };
        assert_eq!(
            s.command(Path::new("/bin/mine"), "hi", Path::new("/w"), None, &o)
                .1
                .as_deref(),
            Some("hi")
        );
        let line = c.terminal_line(Path::new("/bin/mine"), None, Some("it's"), &o);
        if cfg!(unix) {
            assert_eq!(line, "MINE_HOME=/tmp/m TOKEN='a b' /bin/mine 'it'\\''s'");
        }
    }

    #[test]
    fn registry_names() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set(vec![CustomAgent {
            id: 3,
            name: "  Pi agent ".into(),
            ..Default::default()
        }]);
        assert_eq!(name(3), "Pi agent");
        assert_eq!(name(4), "Custom agent (removed)");
        assert!(std::ptr::eq(name(3), name(3)), "interned once");
    }
}
