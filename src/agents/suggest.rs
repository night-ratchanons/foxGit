//! The suggested next message: after a turn ends well, a guess at what you'd say next shows in
//! the empty message box — Tab takes it (`workbench/composer.rs`). A quick guess from the answer
//! comes at once (`guess`: "Yes, go ahead" after "Want me to …?", "Looks good — go ahead" after
//! a plan); when Claude Code is installed, Claude Haiku is asked for a better one on a thread
//! (a tiny call: no tools, no MCP, no settings, no session — under a thousand tokens). On by
//! default; the composer's ⚙ turns it off (`workbench::suggest_on`).

use super::{Line, Role};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

/// A chat's suggestion (not saved).
#[derive(Default)]
pub struct Suggest {
    /// The suggestion and the log length it's for (gone once the chat moves on).
    pub text: Option<(usize, String)>,
    rx: Option<(usize, Receiver<Option<String>>)>,
}

const SYSTEM: &str = "You suggest the user's next message in a coding chat with an AI agent. Reply with only that message: at most 12 words, imperative, in the same language the user writes in, no quotes, no explanation. If nothing obvious comes next, reply NONE.";

impl Suggest {
    /// The suggestion for a log of this length, if any.
    pub fn for_len(&self, len: usize) -> Option<&str> {
        self.text
            .as_ref()
            .filter(|(n, _)| *n == len)
            .map(|(_, t)| t.as_str())
    }

    pub fn clear(&mut self) {
        self.text = None;
        self.rx = None;
    }

    /// A turn just ended well: guess now, and ask Haiku when `ai` (Claude Code's `exe` with the
    /// chat's profile `envs`).
    pub fn start(
        &mut self,
        log: &[Line],
        ai: Option<(PathBuf, Vec<(String, String)>)>,
        ctx: &eframe::egui::Context,
    ) {
        let len = log.len();
        self.text = guess(log).map(|g| (len, g));
        let Some((exe, envs)) = ai else {
            self.rx = None;
            return;
        };
        let prompt = prompt_for(log);
        if prompt.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ask_haiku(&exe, &envs, &prompt));
            ctx.request_repaint();
        });
        self.rx = Some((len, rx));
    }

    /// Haiku's answer came in.
    pub fn poll(&mut self) {
        let Some((len, rx)) = &self.rx else { return };
        if let Ok(r) = rx.try_recv() {
            let len = *len;
            self.rx = None;
            if let Some(t) = r.and_then(|t| clean(&t)) {
                self.text = Some((len, t));
            }
        }
    }
}

/// The end of the chat for Haiku: your last message and the agent's answer after it.
fn prompt_for(log: &[Line]) -> String {
    let you = log.iter().rposition(|l| l.role == Role::You);
    let Some(i) = you else { return String::new() };
    let answer: Vec<&str> = log[i..]
        .iter()
        .filter(|l| l.role == Role::Agent)
        .map(|l| l.text.as_str())
        .collect();
    if answer.is_empty() {
        return String::new();
    }
    let take = |s: &str, n: usize| -> String {
        let c: Vec<char> = s.chars().collect();
        if c.len() <= n {
            s.to_string()
        } else {
            c[c.len() - n..].iter().collect()
        }
    };
    format!(
        "Last message from the user:\n{}\n\nThe agent answered:\n{}\n",
        take(&log[i].text, 1500),
        take(&answer.join("\n\n"), 3000)
    )
}

fn ask_haiku(exe: &std::path::Path, envs: &[(String, String)], prompt: &str) -> Option<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new(exe);
    c.args([
        "-p",
        "--model",
        "haiku",
        "--output-format",
        "text",
        "--no-session-persistence",
        "--tools",
        "",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--disable-slash-commands",
        "--system-prompt",
        SYSTEM,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .current_dir(std::env::temp_dir());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().ok()?;
    child.stdin.take()?.write_all(prompt.as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Haiku's reply as a message (None = nothing to suggest).
fn clean(t: &str) -> Option<String> {
    let t = t.lines().find(|l| !l.trim().is_empty())?.trim();
    let t = t.trim_matches(|c| c == '"' || c == '“' || c == '”' || c == '\'');
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t.chars().count() > 140 {
        return None;
    }
    Some(t.to_string())
}

/// A quick guess from the agent's last answer.
pub fn guess(log: &[Line]) -> Option<String> {
    let last = log.iter().rev().find(|l| l.role == Role::Agent)?;
    let text = last.text.trim();
    let tail: String = text
        .chars()
        .rev()
        .take(300)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let lower = tail.to_lowercase();
    let asks = tail.trim_end().ends_with('?')
        || tail.trim_end().ends_with("ไหม")
        || tail.contains("ไหมครับ");
    if asks
        && [
            "want me to",
            "should i",
            "shall i",
            "would you like",
            "do you want",
            "ให้ผม",
            "ต้องการให้",
        ]
        .iter()
        .any(|k| lower.contains(k))
    {
        return Some(
            if text.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c)) {
                "ได้เลย ทำต่อเลย".to_string()
            } else {
                "Yes, go ahead".to_string()
            },
        );
    }
    if crate::agents::plan_steps(text).len() >= 2 && lower.contains("plan") {
        return Some("Looks good — go ahead and implement it".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_and_cleaning() {
        let log = vec![
            Line::new(Role::You, "Add a rate limit".into()),
            Line::new(
                Role::Agent,
                "Done. Want me to document the RATE variable?".into(),
            ),
        ];
        assert_eq!(guess(&log).as_deref(), Some("Yes, go ahead"));
        let th = vec![Line::new(
            Role::Agent,
            "เสร็จแล้วครับ ต้องการให้ผมเพิ่ม test ด้วยไหมครับ?".into(),
        )];
        assert_eq!(guess(&th).as_deref(), Some("ได้เลย ทำต่อเลย"));
        assert_eq!(guess(&[Line::new(Role::Agent, "All done.".into())]), None);
        assert_eq!(
            clean("\"Document the RATE variable\"\n"),
            Some("Document the RATE variable".into())
        );
        assert_eq!(clean("NONE"), None);
        let p = prompt_for(&log);
        assert!(p.starts_with("Last message from the user:\nAdd a rate limit"));
        assert!(p.contains("The agent answered:\nDone."));
        assert_eq!(prompt_for(&[Line::new(Role::You, "hi".into())]), "");
    }
}
