//! FoxLayers as Claude Code's host. A Claude Code turn runs with
//! `--input-format stream-json --permission-prompt-tool stdio --replay-user-messages`, and its
//! stdin stays open until the turn's `result` — longer while background tasks it started still
//! run (`spawn_run`: a message typed then is a new turn in the same run). That lets the chat:
//! - **answer what it asks** — a `control_request` / `can_use_tool` before a command or an edit
//!   that needs permission, and `AskUserQuestion` (`requires_user_interaction`) → [`Ask`] → a
//!   card in the chat → [`allow_line`] / [`deny_line`] / [`answer_line`];
//! - **steer it while it works** — [`user_line`] written mid-turn is read at its next step (the
//!   CLI echoes it back with `isReplay`, which counts it as taken — [`Io`]);
//! - **stop it cleanly** — [`interrupt_line`] ends the turn with a result instead of a kill.
//!
//! Also here: rules for "Always allow" ([`rule_matches`]) and finding a plan / usage limit in an
//! agent's failure ([`limit_reset`]).

use serde_json::{json, Value};
use std::io::Write;
use std::process::ChildStdin;

/// What the agent asks the chat (Claude Code's `can_use_tool`).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// The request's id (the answer names it).
    pub id: String,
    pub tool: String,
    /// The tool call's input (sent back, possibly with answers).
    pub input: Value,
    /// What it's for ("Create hello.txt in …").
    pub description: String,
    /// "Always allow" rules Claude Code suggests (`Bash(npm test:*)` style contents).
    pub rules: Vec<String>,
    /// AskUserQuestion: the questions (empty = a permission prompt).
    pub questions: Vec<Question>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub question: String,
    /// A short label ("Color").
    pub header: String,
    /// (label, description)
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

impl Ask {
    /// A question for you rather than a permission.
    pub fn is_question(&self) -> bool {
        !self.questions.is_empty()
    }

    /// The one line that says what it wants to do: the command, the file, the address …
    pub fn what(&self) -> String {
        let i = &self.input;
        let s = |k: &str| i[k].as_str().map(str::to_string);
        s("command")
            .or_else(|| s("file_path"))
            .or_else(|| s("notebook_path"))
            .or_else(|| s("url"))
            .or_else(|| s("pattern"))
            .or_else(|| s("path"))
            .or_else(|| s("query"))
            .or_else(|| s("prompt").map(|p| crate::agents::first_line(&p, 160)))
            .unwrap_or_else(|| {
                let t = i.to_string();
                if t == "{}" || t == "null" {
                    String::new()
                } else {
                    crate::agents::first_line(&t, 160)
                }
            })
    }

    /// "Run a command", "Edit a file" … for the card's title.
    pub fn verb(&self) -> &'static str {
        match self.tool.as_str() {
            "Bash" | "PowerShell" => "run a command",
            "Edit" | "MultiEdit" | "NotebookEdit" => "edit a file",
            "Write" => "write a file",
            "Read" => "read a file",
            "WebFetch" => "open a web page",
            "WebSearch" => "search the web",
            "ExitPlanMode" => "start on its plan",
            "Task" | "Agent" => "start a sub-agent",
            t if t.starts_with("mcp__") => "use a connected tool",
            _ => "use a tool",
        }
    }
}

/// What the chat answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// Yes (and a rule to say yes to from now on in this chat).
    Allow(Option<String>),
    /// No, with what to tell it.
    Deny(String),
    /// AskUserQuestion's answers: (question, answer).
    Answers(Vec<(String, String)>),
}

/// A `control_request` line → what it asks (None for anything else).
pub fn parse_ask(v: &Value) -> Option<Ask> {
    if v["type"] != "control_request" || v["request"]["subtype"] != "can_use_tool" {
        return None;
    }
    let r = &v["request"];
    let id = v["request_id"].as_str()?.to_string();
    let tool = r["tool_name"].as_str().unwrap_or("tool").to_string();
    let input = r["input"].clone();
    let questions = if tool == "AskUserQuestion" {
        input["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|q| {
                Some(Question {
                    question: q["question"].as_str()?.to_string(),
                    header: q["header"].as_str().unwrap_or_default().to_string(),
                    options: q["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|o| {
                            Some((
                                o["label"].as_str()?.to_string(),
                                o["description"].as_str().unwrap_or_default().to_string(),
                            ))
                        })
                        .collect(),
                    multi: q["multiSelect"].as_bool().unwrap_or(false),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let rules = r["permission_suggestions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["type"] == "addRules" && s["behavior"] == "allow")
        .flat_map(|s| s["rules"].as_array().into_iter().flatten())
        .filter_map(|rule| {
            let t = rule["toolName"].as_str()?;
            Some(match rule["ruleContent"].as_str() {
                Some(c) if !c.is_empty() => format!("{t}({c})"),
                _ => t.to_string(),
            })
        })
        .collect();
    Some(Ask {
        id,
        description: r["description"].as_str().unwrap_or_default().to_string(),
        tool,
        input,
        rules,
        questions,
    })
}

/// Our echo of a message we sent (`isReplay`), not Claude Code's own local-command output.
pub fn is_replay_of_ours(v: &Value) -> bool {
    if v["type"] != "user" || v["isReplay"] != true {
        return false;
    }
    let text = match &v["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    !text.starts_with("<local-command") && !text.starts_with("<command-")
}

/// A user message on stdin.
pub fn user_line(text: &str) -> String {
    json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
    })
    .to_string()
}

/// Yes to a request (`always` = the rules to remember for the rest of this run).
pub fn allow_line(ask: &Ask, always: &[String]) -> String {
    let mut resp = json!({ "behavior": "allow", "updatedInput": ask.input });
    if !always.is_empty() {
        let rules: Vec<Value> = always
            .iter()
            .map(|r| {
                let (tool, content) = split_rule(r);
                match content {
                    Some(c) => json!({ "toolName": tool, "ruleContent": c }),
                    None => json!({ "toolName": tool }),
                }
            })
            .collect();
        resp["updatedPermissions"] = json!([{
            "type": "addRules",
            "rules": rules,
            "behavior": "allow",
            "destination": "session",
        }]);
    }
    control_response(&ask.id, resp)
}

/// No to a request, with what to tell the agent.
pub fn deny_line(ask: &Ask, note: &str) -> String {
    let message = if note.trim().is_empty() {
        "The user said no to this. Don't try it another way — ask or do something else.".to_string()
    } else {
        format!("The user said no to this: {}", note.trim())
    };
    control_response(&ask.id, json!({ "behavior": "deny", "message": message }))
}

/// Answers to AskUserQuestion (question → answer; several picks joined with ", ").
pub fn answer_line(ask: &Ask, answers: &[(String, String)]) -> String {
    let mut input = ask.input.clone();
    let map: serde_json::Map<String, Value> = answers
        .iter()
        .map(|(q, a)| (q.clone(), Value::String(a.clone())))
        .collect();
    input["answers"] = Value::Object(map);
    control_response(
        &ask.id,
        json!({ "behavior": "allow", "updatedInput": input }),
    )
}

fn control_response(id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": id, "response": response },
    })
    .to_string()
}

/// Stop the running turn (it ends with a result).
pub fn interrupt_line(n: u64) -> String {
    json!({
        "type": "control_request",
        "request_id": format!("foxlayers-interrupt-{n}"),
        "request": { "subtype": "interrupt" },
    })
    .to_string()
}

/// `Bash(npm test:*)` → ("Bash", Some("npm test:*")); `Edit` → ("Edit", None).
fn split_rule(rule: &str) -> (&str, Option<&str>) {
    match rule.split_once('(') {
        Some((t, rest)) if rest.ends_with(')') => (t, Some(&rest[..rest.len() - 1])),
        _ => (rule, None),
    }
}

/// An "Always allow" rule covers this request: same tool, and its content equals the command /
/// path, or is a prefix ending in `:*` / `*`.
pub fn rule_matches(rule: &str, ask: &Ask) -> bool {
    let (tool, content) = split_rule(rule);
    if tool != ask.tool || ask.is_question() {
        return false;
    }
    let Some(c) = content else { return true };
    let what = ask.what();
    if let Some(prefix) = c.strip_suffix(":*").or_else(|| c.strip_suffix('*')) {
        what.starts_with(prefix.trim_end())
    } else {
        what == c
    }
}

/// The rule "Always allow" offers for a request: Claude Code's own suggestion, else the
/// command's first word (`Bash(npm:*)`), else the whole tool.
pub fn suggested_rule(ask: &Ask) -> String {
    if let Some(r) = ask.rules.first() {
        return r.clone();
    }
    match ask.tool.as_str() {
        "Bash" => {
            let cmd = ask.what();
            match cmd.split_whitespace().next() {
                Some(first) if !first.is_empty() => format!("Bash({first}:*)"),
                _ => "Bash".into(),
            }
        }
        t => t.to_string(),
    }
}

/// The open stdin of a Claude Code turn, and how many of our messages it has taken in.
#[derive(Default)]
pub struct Io {
    stdin: Option<ChildStdin>,
    /// User messages written / echoed back as taken.
    pub sent: usize,
    pub taken: usize,
    /// Messages typed while it worked that it hasn't taken in yet (oldest first): if the run
    /// ends without them, they go next instead of getting lost.
    pub steered: std::collections::VecDeque<String>,
    interrupts: u64,
}

impl Io {
    pub fn new(stdin: ChildStdin) -> Io {
        Io {
            stdin: Some(stdin),
            ..Default::default()
        }
    }

    pub fn open(&self) -> bool {
        self.stdin.is_some()
    }

    pub fn write(&mut self, line: &str) -> bool {
        let Some(s) = self.stdin.as_mut() else {
            return false;
        };
        let ok = s
            .write_all(line.as_bytes())
            .and_then(|_| s.write_all(b"\n"))
            .and_then(|_| s.flush())
            .is_ok();
        if !ok {
            self.stdin = None;
        }
        ok
    }

    /// A user message (counted, so the turn waits for it to be taken).
    pub fn send(&mut self, text: &str) -> bool {
        let ok = self.write(&user_line(text));
        if ok {
            self.sent += 1;
            self.steered.push_back(text.to_string());
        }
        ok
    }

    /// One of our messages was taken in (the first one is the turn's own prompt).
    pub fn took(&mut self) {
        self.taken += 1;
        if self.taken > 1 {
            self.steered.pop_front();
        }
    }

    pub fn interrupt(&mut self) -> bool {
        self.interrupts += 1;
        let n = self.interrupts;
        self.write(&interrupt_line(n))
    }

    /// After a `result`: close stdin when every message we sent was taken in (the CLI then
    /// exits); a message it hasn't read yet starts another turn in the same run.
    pub fn result(&mut self) -> bool {
        if self.taken >= self.sent {
            self.stdin = None;
            true
        } else {
            false
        }
    }

    pub fn close(&mut self) {
        self.stdin = None;
    }
}

/// A failure that's a usage / plan limit, and when it lifts (Unix seconds) if it says so.
/// `Some(None)` = a limit, time unknown. Knows Claude Code's "Claude AI usage limit
/// reached|<epoch>", "You've hit your limit · resets 3pm", Codex's "You've hit your usage limit
/// … try again at 3:45 PM" and plain "rate limit" wording.
pub fn limit_reset(text: &str, now: i64) -> Option<Option<i64>> {
    let lower = text.to_lowercase();
    let limit = lower.contains("usage limit")
        || lower.contains("hit your limit")
        || lower.contains("rate limit")
        || lower.contains("limit reached")
        || lower.contains("quota");
    if !limit {
        return None;
    }
    // "…usage limit reached|1797246600"
    if let Some((_, tail)) = text.split_once('|') {
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(t) = digits.parse::<i64>() {
            if t > now {
                return Some(Some(t));
            }
        }
    }
    // "resets 3pm" / "try again at 3:45 PM" / "resets at 15:00"
    for key in ["resets at ", "resets ", "try again at ", "again at "] {
        if let Some(i) = lower.find(key) {
            if let Some(t) = clock_after(&lower[i + key.len()..], now) {
                return Some(Some(t));
            }
        }
    }
    Some(None)
}

/// "3pm", "3:45 pm", "15:00" (local time) → the next such moment after `now`.
fn clock_after(s: &str, now: i64) -> Option<i64> {
    use chrono::{Local, TimeZone, Timelike};
    let s = s.trim_start();
    let num: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ':')
        .collect();
    if num.is_empty() {
        return None;
    }
    let rest = s[num.len()..].trim_start();
    let (mut h, m) = match num.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None => (num.parse::<u32>().ok()?, 0),
    };
    if rest.starts_with("pm") || rest.starts_with("p.m") {
        if h < 12 {
            h += 12;
        }
    } else if (rest.starts_with("am") || rest.starts_with("a.m")) && h == 12 {
        h = 0;
    }
    if h > 23 || m > 59 {
        return None;
    }
    let base = Local.timestamp_opt(now, 0).single()?;
    let today = base.with_hour(h)?.with_minute(m)?.with_second(0)?;
    let t = today.timestamp();
    Some(if t > now { t } else { t + 24 * 3600 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code 2.1.330's own lines (a permission prompt and AskUserQuestion).
    const BASH: &str = r#"{"type": "control_request", "request_id": "186054b4", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "display_name": "Bash", "input": {"command": "touch /tmp/w/hello.txt", "description": "Create hello.txt"}, "description": "Create hello.txt", "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "touch /tmp/w/hello.txt"}], "behavior": "allow", "destination": "localSettings"}, {"type": "addDirectories", "directories": ["/tmp/w"], "destination": "session"}]}}"#;
    const ASK: &str = r#"{"type": "control_request", "request_id": "f2344bc9", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "display_name": "AskUserQuestion", "input": {"questions": [{"question": "Which color do you like?", "header": "Color", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]}, "tool_use_id": "toolu_019B", "requires_user_interaction": true}}"#;

    #[test]
    fn requests_are_read() {
        let a = parse_ask(&serde_json::from_str(BASH).unwrap()).unwrap();
        assert_eq!(a.id, "186054b4");
        assert_eq!(a.tool, "Bash");
        assert_eq!(a.what(), "touch /tmp/w/hello.txt");
        assert_eq!(a.verb(), "run a command");
        assert_eq!(a.rules, ["Bash(touch /tmp/w/hello.txt)"]);
        assert!(!a.is_question());
        let q = parse_ask(&serde_json::from_str(ASK).unwrap()).unwrap();
        assert!(q.is_question());
        assert_eq!(q.questions[0].header, "Color");
        assert_eq!(
            q.questions[0].options,
            [
                ("Red".to_string(), "Choose red".to_string()),
                ("Blue".to_string(), "Choose blue".to_string())
            ]
        );
        assert!(parse_ask(&json!({"type": "control_response"})).is_none());
    }

    #[test]
    fn answers_are_written() {
        let a = parse_ask(&serde_json::from_str(BASH).unwrap()).unwrap();
        let v: Value = serde_json::from_str(&allow_line(&a, &[])).unwrap();
        assert_eq!(v["type"], "control_response");
        assert_eq!(v["response"]["request_id"], "186054b4");
        assert_eq!(v["response"]["response"]["behavior"], "allow");
        assert_eq!(
            v["response"]["response"]["updatedInput"]["command"],
            "touch /tmp/w/hello.txt"
        );
        let v: Value = serde_json::from_str(&allow_line(&a, &["Bash(npm test:*)".into()])).unwrap();
        let rule = &v["response"]["response"]["updatedPermissions"][0]["rules"][0];
        assert_eq!(
            (rule["toolName"].as_str(), rule["ruleContent"].as_str()),
            (Some("Bash"), Some("npm test:*"))
        );
        let v: Value = serde_json::from_str(&deny_line(&a, "use the temp dir")).unwrap();
        assert_eq!(v["response"]["response"]["behavior"], "deny");
        assert!(v["response"]["response"]["message"]
            .as_str()
            .unwrap()
            .contains("use the temp dir"));
        let q = parse_ask(&serde_json::from_str(ASK).unwrap()).unwrap();
        let v: Value = serde_json::from_str(&answer_line(
            &q,
            &[("Which color do you like?".into(), "Blue".into())],
        ))
        .unwrap();
        assert_eq!(
            v["response"]["response"]["updatedInput"]["answers"]["Which color do you like?"],
            "Blue"
        );
        assert_eq!(
            v["response"]["response"]["updatedInput"]["questions"][0]["header"],
            "Color"
        );
        let v: Value = serde_json::from_str(&user_line("say \"hi\"\nthen stop")).unwrap();
        assert_eq!(v["message"]["content"][0]["text"], "say \"hi\"\nthen stop");
        assert!(!user_line("a\nb").contains('\n'), "one line on stdin");
        let v: Value = serde_json::from_str(&interrupt_line(2)).unwrap();
        assert_eq!(v["request"]["subtype"], "interrupt");
    }

    #[test]
    fn always_allow_rules() {
        let a = parse_ask(&serde_json::from_str(BASH).unwrap()).unwrap();
        assert!(rule_matches("Bash(touch /tmp/w/hello.txt)", &a));
        assert!(rule_matches("Bash(touch:*)", &a));
        assert!(rule_matches("Bash", &a));
        assert!(!rule_matches("Bash(rm:*)", &a));
        assert!(!rule_matches("Edit", &a));
        assert_eq!(suggested_rule(&a), "Bash(touch /tmp/w/hello.txt)");
        let mut b = a.clone();
        b.rules.clear();
        b.input = json!({"command": "npm run build"});
        assert_eq!(suggested_rule(&b), "Bash(npm:*)");
        // a question is never answered by a rule
        let q = parse_ask(&serde_json::from_str(ASK).unwrap()).unwrap();
        assert!(!rule_matches("AskUserQuestion", &q));
    }

    #[test]
    fn replays_of_our_messages() {
        let ours = json!({"type": "user", "isReplay": true, "message": {"content": [{"type": "text", "text": "Change of plan"}]}});
        let local = json!({"type": "user", "isReplay": true, "message": {"content": "<local-command-stdout>Compacted</local-command-stdout>"}});
        let tool = json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "x"}]}});
        assert!(is_replay_of_ours(&ours));
        assert!(!is_replay_of_ours(&local));
        assert!(!is_replay_of_ours(&tool));
    }

    #[test]
    fn limits_and_when_they_lift() {
        let now = 1_797_000_000;
        assert_eq!(
            limit_reset("Claude AI usage limit reached|1797246600", now),
            Some(Some(1_797_246_600))
        );
        assert_eq!(limit_reset("Fix the login bug", now), None);
        assert_eq!(limit_reset("Rate limit exceeded", now), Some(None));
        // a clock time: the next one after now, within a day
        let t = limit_reset("You've hit your limit · resets 3pm (Asia/Bangkok)", now)
            .unwrap()
            .unwrap();
        assert!(t > now && t <= now + 24 * 3600);
        let t = limit_reset("You've hit your usage limit. Try again at 3:45 PM.", now)
            .unwrap()
            .unwrap();
        assert!(t > now && t <= now + 24 * 3600);
        use chrono::{Local, TimeZone, Timelike};
        let lt = Local.timestamp_opt(t, 0).unwrap();
        assert_eq!((lt.hour(), lt.minute()), (15, 45));
    }
}
