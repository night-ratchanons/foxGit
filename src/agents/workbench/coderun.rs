//! ▶ Run on the shell code blocks of an agent's answer (```` ```bash ```` / `sh` / `shell` / `zsh`
//! / `console`): the block runs in the chat's folder with `sh -c` (`cmd /C` on Windows) and the
//! login `PATH`, on a thread; its output shows under the block — ✓ / ✗ exit status, time, Copy,
//! and Send to chat (the command and its output as a fenced block in the message box). ■ Stop
//! ends it and what it started; it stops by itself after [`MAX_TIME`] and keeps the last
//! [`MAX_OUTPUT`] of its output.
//!
//! The state is `ChatState::runs`, keyed by (the answer's log line, the block's number). The
//! pure parts (`runnable`, `script`, `clean_output`, `chat_text`) are unit-tested.

use super::{button_parts, Btn, Look};
use crate::agents::Task;
use crate::markdown::CodeInfo;
use eframe::egui;
use egui::{pos2, vec2, Margin, RichText, Stroke};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Output kept per run (its end).
pub const MAX_OUTPUT: usize = 200 * 1024;
/// A run is stopped after this.
pub const MAX_TIME: Duration = Duration::from_secs(10 * 60);
/// Output that Send to chat puts in the message box (its end).
const SEND_MAX: usize = 16 * 1024;

/// Whether a code block of this language gets ▶ Run.
pub fn runnable(lang: &str) -> bool {
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "bash" | "sh" | "shell" | "zsh" | "console"
    )
}

/// What runs for a block. `console` blocks (and shell blocks written with `$ ` prompts) keep
/// only their commands: the prompt (`$ `, and `% ` in `console`) taken off, a `\`-continued line
/// kept with its command, output lines skipped.
pub fn script(lang: &str, code: &str) -> String {
    let console = lang.eq_ignore_ascii_case("console");
    let prompt = |l: &str| -> Option<String> {
        let t = l.trim_start();
        if let Some(c) = t.strip_prefix("$ ") {
            return Some(c.to_string());
        }
        if console {
            if let Some(c) = t.strip_prefix("% ") {
                return Some(c.to_string());
            }
        }
        (t == "$" || (console && t == "%")).then(String::new)
    };
    if !code.lines().any(|l| prompt(l).is_some()) {
        return code.trim_end().to_string();
    }
    let mut out: Vec<String> = Vec::new();
    let mut cont = false;
    for l in code.lines() {
        if cont {
            out.push(l.trim_end().to_string());
            cont = l.trim_end().ends_with('\\');
            continue;
        }
        if let Some(cmd) = prompt(l) {
            let cmd = cmd.trim_end();
            if !cmd.is_empty() {
                out.push(cmd.to_string());
                cont = cmd.ends_with('\\');
            }
        }
    }
    out.join("\n")
}

/// Terminal output as text: colour / cursor escapes dropped, a line rewritten with `\r`
/// (progress bars) shown as it ended.
pub fn clean_output(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            s.push(c);
            continue;
        }
        match it.peek() {
            Some('[') => {
                it.next();
                for d in it.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            Some(']') => {
                it.next();
                while let Some(d) = it.next() {
                    if d == '\x07' {
                        break;
                    }
                    if d == '\x1b' {
                        if it.peek() == Some(&'\\') {
                            it.next();
                        }
                        break;
                    }
                }
            }
            Some(_) => {
                it.next();
            }
            None => {}
        }
    }
    s.split('\n')
        .map(|l| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            l.rsplit('\r').next().unwrap_or(l)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub struct End {
    /// Its exit code (None: ended by a signal, stopped, or didn't start).
    pub code: Option<i32>,
    pub secs: f32,
    /// "Stopped", "Stopped after 10 minutes", "Couldn't start it: …".
    pub note: Option<String>,
}

/// "1.4 s", "2:05".
pub fn duration(secs: f32) -> String {
    if secs < 60.0 {
        format!("{secs:.1} s")
    } else {
        let s = secs as u64;
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// What Send to chat adds to the message box: the command and its output (the end of it) as a
/// fenced block, then how it ended.
pub fn chat_text(script: &str, output: &str, end: Option<&End>) -> String {
    let mut out = output.trim_end().to_string();
    if out.len() > SEND_MAX {
        let mut cut = out.len() - SEND_MAX;
        while !out.is_char_boundary(cut) {
            cut += 1;
        }
        let tail = &out[cut..];
        let tail = tail.split_once('\n').map_or(tail, |(_, t)| t);
        out = format!("… (earlier output cut)\n{tail}");
    }
    let cmd = script
        .lines()
        .map(|l| format!("$ {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let fence = if out.contains("```") || script.contains("```") {
        "````"
    } else {
        "```"
    };
    let status = match end {
        Some(End { note: Some(n), .. }) => n.clone(),
        Some(End {
            code: Some(c),
            secs,
            ..
        }) => format!("exit status {c}, {}", duration(*secs)),
        Some(End { secs, .. }) => format!("no exit status, {}", duration(*secs)),
        None => "still running".into(),
    };
    let body = if out.is_empty() {
        cmd
    } else {
        format!("{cmd}\n{out}")
    };
    format!("{fence}console\n{body}\n{fence}\n({status})")
}

#[derive(Default)]
struct Shared {
    out: Vec<u8>,
    /// Bytes dropped from the front (over `MAX_OUTPUT`).
    dropped: usize,
    /// Bumped with every change (the text is rebuilt only then).
    gen: u64,
    end: Option<End>,
}

impl Shared {
    fn push(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
        if self.out.len() > MAX_OUTPUT {
            // drop to ¾ of the limit, at a line start
            let mut cut = self.out.len() - MAX_OUTPUT * 3 / 4;
            if let Some(nl) = self.out[cut..].iter().position(|c| *c == b'\n') {
                cut += nl + 1;
            }
            self.out.drain(..cut);
            self.dropped += cut;
        }
        self.gen += 1;
    }
}

/// One block's run (`ChatState::runs`).
pub struct Run {
    /// What ran (the block's commands).
    pub script: String,
    started: Instant,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    /// The output box is unfolded.
    pub open: bool,
    /// The output as text, for `Shared::gen`.
    text: (u64, String),
}

impl Drop for Run {
    fn drop(&mut self) {
        // a discarded chat (or the app) doesn't leave it running
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Run {
    /// Start `script` in `dir` on a thread.
    pub fn start(dir: &Path, script: String, ctx: &egui::Context) -> Run {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (dir, s, sh, st, ctx) = (
            dir.to_path_buf(),
            script.clone(),
            shared.clone(),
            stop.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || execute(&dir, &s, sh, &st, &ctx));
        Run {
            script,
            started: Instant::now(),
            shared,
            stop,
            open: true,
            text: (u64::MAX, String::new()),
        }
    }

    /// Dev only: a run that already ended with this output (demos — nothing runs).
    #[cfg(debug_assertions)]
    pub fn finished(script: &str, output: &str, code: i32, secs: f32) -> Run {
        let shared = Shared {
            out: output.as_bytes().to_vec(),
            end: Some(End {
                code: Some(code),
                secs,
                note: None,
            }),
            gen: 1,
            ..Default::default()
        };
        Run {
            script: script.to_string(),
            started: Instant::now(),
            shared: Arc::new(Mutex::new(shared)),
            stop: Arc::new(AtomicBool::new(false)),
            open: true,
            text: (u64::MAX, String::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn running(&self) -> bool {
        self.lock().end.is_none()
    }

    pub fn end(&self) -> Option<End> {
        self.lock().end.clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// The output so far as text, and how many bytes before it weren't kept.
    pub fn output(&mut self) -> (&str, usize) {
        let (gen, dropped, raw) = {
            let s = self.lock();
            if s.gen == self.text.0 {
                (s.gen, s.dropped, None)
            } else {
                (
                    s.gen,
                    s.dropped,
                    Some(String::from_utf8_lossy(&s.out).into_owned()),
                )
            }
        };
        if let Some(raw) = raw {
            self.text = (gen, clean_output(&raw));
        }
        (&self.text.1, dropped)
    }
}

fn command(script: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // cmd runs one line: the block's lines one after the other
        let line = script
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" && ");
        let mut c = Command::new("cmd");
        c.arg("/C").raw_arg(line);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        // its own process group: Stop ends what it started too
        c.process_group(0);
        c
    }
}

/// End the run and what it started.
fn kill_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        let group = |sig: &str| {
            let _ = Command::new("kill")
                .args([sig, "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        };
        group("-TERM");
        for _ in 0..10 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        group("-KILL");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

fn execute(
    dir: &Path,
    script: &str,
    shared: Arc<Mutex<Shared>>,
    stop: &AtomicBool,
    ctx: &egui::Context,
) {
    let t0 = Instant::now();
    let finish = |code: Option<i32>, note: Option<String>| {
        let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
        s.end = Some(End {
            code,
            secs: t0.elapsed().as_secs_f32(),
            note,
        });
        s.gen += 1;
        drop(s);
        ctx.request_repaint();
    };
    let pipe = std::io::pipe().and_then(|(r, w)| Ok((r, w.try_clone()?, w)));
    let (mut reader, w_out, w_err) = match pipe {
        Ok(p) => p,
        Err(e) => return finish(None, Some(format!("Couldn't start it: {e}"))),
    };
    let mut cmd = command(script);
    if let Some(path) = crate::shellenv::path() {
        cmd.env("PATH", path);
    }
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(w_out)
        .stderr(w_err);
    let spawned = cmd.spawn();
    // our ends of the pipe go, so the reader sees its end once the command's are closed
    drop(cmd);
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return finish(None, Some(format!("Couldn't start it: {e}"))),
    };
    let done = Arc::new(AtomicBool::new(false));
    {
        let (done, ctx, shared) = (done.clone(), ctx.clone(), shared.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(&buf[..n]);
                        ctx.request_repaint();
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
        });
    }
    let mut note = None;
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) => {}
            Err(_) => break None,
        }
        let timed_out = t0.elapsed() >= MAX_TIME;
        if stop.load(Ordering::SeqCst) || timed_out {
            note = Some(if timed_out {
                format!("Stopped after {} minutes", MAX_TIME.as_secs() / 60)
            } else {
                "Stopped".to_string()
            });
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // the last of its output (something it left running may keep the pipe open)
    let until = Instant::now() + Duration::from_millis(1500);
    while !done.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    finish(code, note);
}

/// `text` added to the message box (after what's there, a blank line between).
pub fn append_to_input(input: &mut String, text: &str) {
    let keep = input.trim_end().len();
    input.truncate(keep);
    if !input.is_empty() {
        input.push_str("\n\n");
    }
    input.push_str(text);
    input.push('\n');
}

/// A folder for a hover text ("~/…").
fn short_path(p: &Path) -> String {
    let s = p.display().to_string();
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

fn link(ui: &mut egui::Ui, text: &str, lk: &Look) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).size(11.5).color(lk.p.accent_hover))
            .sense(egui::Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `markdown::show_hooked`'s hook for the answer on log line `line`: ▶ Run / ■ Stop over a
/// shell block's top right corner, and its output under it.
pub(super) fn hook(ui: &mut egui::Ui, t: &mut Task, lk: &Look, line: usize, code: &CodeInfo) {
    let ready = t.worktree_ready;
    if let Some(text) = block(ui, &mut t.x.wb.runs, &t.worktree, ready, lk, line, code) {
        append_to_input(&mut t.input, &text);
        t.x.wb.focus_input = true;
    }
}

/// [`hook`] on the chat's runs and folder; returns what Send to chat asks to add.
fn block(
    ui: &mut egui::Ui,
    runs: &mut HashMap<(usize, usize), Run>,
    dir: &Path,
    ready: bool,
    lk: &Look,
    line: usize,
    code: &CodeInfo,
) -> Option<String> {
    if !runnable(code.lang) {
        return None;
    }
    let p = lk.p;
    let key = (line, code.index);
    let running = runs.get(&key).is_some_and(Run::running);
    let ready = ready && !code.code.trim().is_empty();
    let (label, color) = if running {
        ("■ Stop", lk.stop_text)
    } else {
        ("▶ Run", p.text)
    };
    let enabled = ready || running;
    let w = super::button_width(ui, label, Btn::Sel);
    let r = egui::Rect::from_min_size(
        pos2(code.rect.right() - w - 6.0, code.rect.top() + 5.0),
        vec2(w, 20.0),
    );
    let c = if enabled {
        color
    } else {
        color.gamma_multiply(0.45)
    };
    // over the block, in a child that takes no room in the answer's layout (`put` would move
    // the cursor back up to the button)
    let mut over = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r)
            .id_salt(("md_run_button", key)),
    );
    let resp = button_parts(&mut over, &[(label, c)], Btn::Sel, enabled);
    let shell = if cfg!(windows) { "cmd /C" } else { "sh -c" };
    let resp = if running {
        resp.on_hover_text("Stop it, and what it started")
    } else {
        resp.on_hover_text(format!(
            "Run it in the chat's folder, {} ({shell}) — its output shows here",
            short_path(dir)
        ))
        .on_disabled_hover_text("Once the chat's copy of the project is ready")
    };
    if resp.clicked() {
        if running {
            if let Some(run) = runs.get(&key) {
                run.stop();
            }
        } else {
            let s = script(code.lang, code.code);
            if !s.trim().is_empty() {
                runs.insert(key, Run::start(dir, s, ui.ctx()));
            }
        }
    }
    let run = runs.get_mut(&key)?;
    // right under its block
    ui.add_space(4.0 - ui.spacing().item_spacing.y);
    let mut send = None;
    let mut close = false;
    output(ui, run, lk, key, &mut send, &mut close);
    if close {
        runs.remove(&key);
    }
    send
}

/// The output box under a block: ▾ fold, the status (running / ✓ 0 / ✗ n) and time, Copy,
/// Send to chat, ✕; the output in monospace.
fn output(
    ui: &mut egui::Ui,
    run: &mut Run,
    lk: &Look,
    key: (usize, usize),
    send: &mut Option<String>,
    close: &mut bool,
) {
    let p = lk.p;
    let end = run.end();
    if end.is_none() {
        // the clock
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    egui::Frame::new()
        .fill(lk.term_bg)
        .stroke(Stroke::new(1.0, lk.line))
        .corner_radius(6.0)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (rect, r) = ui.allocate_exact_size(vec2(12.0, 16.0), egui::Sense::click());
                let cc = if r.hovered() { p.text } else { p.faint };
                crate::theme::paint_caret(ui.painter(), rect.center(), run.open, cc);
                if r.on_hover_text(if run.open {
                    "Fold the output"
                } else {
                    "Show the output"
                })
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                {
                    run.open = !run.open;
                }
                match &end {
                    None => {
                        ui.add(egui::Spinner::new().size(11.0));
                        ui.label(
                            RichText::new(format!(
                                "Running · {}",
                                super::model::clock(run.started.elapsed().as_secs())
                            ))
                            .size(11.5)
                            .color(p.accent_hover),
                        );
                    }
                    Some(e) => {
                        // ✓ 0 / ✗ n, the marks painted (not every font has them)
                        let (icon, c) = match e.code {
                            Some(0) => ("check", p.green),
                            _ => ("x", p.red),
                        };
                        let (r, _) = ui.allocate_exact_size(vec2(12.0, 16.0), egui::Sense::hover());
                        crate::icons::paint(ui.painter(), icon, r.center(), 12.0, c);
                        if let Some(code) = e.code {
                            ui.label(
                                RichText::new(code.to_string())
                                    .size(11.5)
                                    .monospace()
                                    .color(c),
                            )
                            .on_hover_text("Its exit status");
                        }
                        let facts = match &e.note {
                            Some(n) => format!("{n} · {}", duration(e.secs)),
                            None => duration(e.secs),
                        };
                        ui.label(RichText::new(facts).size(11.5).color(p.faint));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if end.is_some() {
                        let (r, resp) =
                            ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::click());
                        let c = if resp.hovered() { p.text } else { p.faint };
                        crate::icons::paint(ui.painter(), "x", r.center(), 12.0, c);
                        if resp
                            .on_hover_text("Close the output")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            *close = true;
                        }
                    }
                    if link(ui, "Send to chat", lk)
                        .on_hover_text("Put the command and its output in the message box")
                        .clicked()
                    {
                        let script = run.script.clone();
                        let (out, _) = run.output();
                        *send = Some(chat_text(&script, out, end.as_ref()));
                    }
                    if link(ui, "Copy", lk)
                        .on_hover_text("Copy the output")
                        .clicked()
                    {
                        let (out, _) = run.output();
                        ui.ctx().copy_text(out.to_string());
                    }
                });
            });
            if !run.open {
                return;
            }
            let running = end.is_none();
            let (out, dropped) = run.output();
            if dropped > 0 {
                ui.label(
                    RichText::new(format!(
                        "… {} KB of earlier output not kept",
                        dropped.div_ceil(1024)
                    ))
                    .size(11.0)
                    .color(p.faint),
                );
            }
            if out.trim().is_empty() {
                ui.label(
                    RichText::new(if running {
                        "No output yet"
                    } else {
                        "No output"
                    })
                    .size(11.5)
                    .color(p.faint),
                );
                return;
            }
            egui::ScrollArea::both()
                .id_salt(("md_run_out", key))
                .max_height(260.0)
                .auto_shrink([false, true])
                .stick_to_bottom(running)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(out.trim_end())
                                .monospace()
                                .size(11.5)
                                .color(p.text),
                        )
                        .extend(),
                    );
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        for l in ["bash", "sh", "shell", "zsh", "console", "Bash"] {
            assert!(runnable(l), "{l}");
        }
        for l in ["", "rust", "powershell", "mermaid", "text"] {
            assert!(!runnable(l), "{l}");
        }
    }

    #[test]
    fn console_prompts_are_stripped() {
        let block = "$ cargo test --lib \\\n    orders\n   Compiling shop v0.1.0\ntest result: ok\n% ls\nsrc\n$\n$ echo \"done\"\n";
        assert_eq!(
            script("console", block),
            "cargo test --lib \\\n    orders\nls\necho \"done\""
        );
        // `%` is a prompt only in console blocks
        assert_eq!(
            script("bash", "$ npm i\nadded 3 packages\n% not a prompt"),
            "npm i"
        );
        // shell blocks without prompts run as written
        assert_eq!(
            script("bash", "# build it\ncargo build\necho $HOME\n\n"),
            "# build it\ncargo build\necho $HOME"
        );
        // a console block without prompts too
        assert_eq!(script("console", "git status"), "git status");
    }

    #[test]
    fn output_is_cleaned() {
        assert_eq!(
            clean_output(
                "\x1b[32mok\x1b[0m line\r\nprogress 10%\rprogress 100%\n\x1b]0;title\x07done"
            ),
            "ok line\nprogress 100%\ndone"
        );
    }

    #[test]
    fn text_for_the_chat() {
        let end = End {
            code: Some(1),
            secs: 2.5,
            note: None,
        };
        assert_eq!(
            chat_text("cargo test\necho hi", "error[E0308]\n\n", Some(&end)),
            "```console\n$ cargo test\n$ echo hi\nerror[E0308]\n```\n(exit status 1, 2.5 s)"
        );
        let stopped = End {
            code: None,
            secs: 70.0,
            note: Some("Stopped".into()),
        };
        assert_eq!(
            chat_text("sleep 100", "", Some(&stopped)),
            "```console\n$ sleep 100\n```\n(Stopped)"
        );
        // fences in the output: a longer fence
        assert!(chat_text("cat a.md", "```rust\n```", Some(&end)).starts_with("````console"));
        // long output: its end
        let long = "x\n".repeat(20_000);
        let t = chat_text("yes x", &long, Some(&end));
        assert!(t.len() < SEND_MAX + 200 && t.contains("… (earlier output cut)"));
        let mut input = "Look at this:  \n".to_string();
        append_to_input(&mut input, "```console\n$ ls\n```");
        assert_eq!(input, "Look at this:\n\n```console\n$ ls\n```\n");
        let mut empty = String::new();
        append_to_input(&mut empty, "a");
        assert_eq!(empty, "a\n");
        assert_eq!(duration(1.44), "1.4 s");
        assert_eq!(duration(125.0), "2:05");
    }

    #[test]
    fn output_keeps_its_end() {
        let mut s = Shared::default();
        let line = vec![b'a'; 1023];
        for _ in 0..400 {
            s.push(&line);
            s.push(b"\n");
        }
        assert!(s.out.len() <= MAX_OUTPUT && s.dropped > 0);
        assert_eq!(s.out.len() + s.dropped, 400 * 1024);
        assert_eq!(s.out.first(), Some(&b'a'));
    }

    #[cfg(unix)]
    fn wait(run: &Run) -> End {
        let t0 = Instant::now();
        while run.running() {
            assert!(t0.elapsed() < Duration::from_secs(20), "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
        run.end().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn runs_in_the_folder_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("marker.txt"), "here").unwrap();
        let ctx = egui::Context::default();
        let mut run = Run::start(
            dir.path(),
            "cat marker.txt\necho; echo oops >&2\nexit 3".into(),
            &ctx,
        );
        let end = wait(&run);
        assert_eq!(end.code, Some(3));
        assert_eq!(run.output().0, "here\noops\n");
        // Stop ends it and what it started
        let run = Run::start(dir.path(), "sleep 30 & sleep 30; echo never".into(), &ctx);
        std::thread::sleep(Duration::from_millis(200));
        let t0 = Instant::now();
        run.stop();
        let end = wait(&run);
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!(end.note.as_deref(), Some("Stopped"));
        assert_eq!(end.code, None);
    }
}
