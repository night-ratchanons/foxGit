//! What the agent pages offer besides free text: prompt snippets (built in + your own), model
//! suggestions per agent, and profiles (separate accounts / configs per agent CLI).

use crate::agents::AgentKind;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

impl Snippet {
    fn new(name: &str, text: &str) -> Self {
        Snippet {
            name: name.into(),
            text: text.into(),
        }
    }
}

/// Ready-made messages shown as chips above the message box.
pub fn builtin() -> Vec<Snippet> {
    vec![
        Snippet::new("Plan first", "Before changing anything, write a short step-by-step plan and wait for my go."),
        Snippet::new("Write tests", "Add tests for the changes you made and run them. Fix anything that fails."),
        Snippet::new("Run & fix tests", "Run the project's test suite, find the failing tests and fix them. Don't weaken the tests."),
        Snippet::new("Review yourself", "Review your changes like a strict senior engineer: bugs, edge cases, error handling, naming, dead code. Fix what you find and list what you changed."),
        Snippet::new("Explain", "Explain what you changed and why, file by file, in a few bullet points."),
        Snippet::new("Simplify", "Make your changes smaller and simpler without changing behaviour."),
        Snippet::new("Lint & format", "Run the project's linter and formatter and fix every warning in the files you touched."),
        Snippet::new("Commit", "Commit your work with a clear commit message in this repository's style."),
        Snippet::new("Continue", "Continue."),
    ]
}

/// Model suggestions (value, label). The empty value means the agent's default.
pub fn models(kind: AgentKind) -> &'static [(&'static str, &'static str)] {
    match kind {
        // full model ids (Claude Code's `--model` takes them as well as the opus / sonnet aliases)
        AgentKind::Claude => &[
            ("", "Default"),
            ("claude-opus-5-5", "Opus 5.5"),
            ("claude-sonnet-5-5", "Sonnet 5.5 — faster"),
            ("claude-haiku-5-5", "Haiku 5.5 — fastest"),
            ("claude-fable-5-2", "Fable 5.2 — most capable, pricier"),
        ],
        AgentKind::Codex => &[("", "Default")],
        AgentKind::Hermes => &[("", "Default")],
        AgentKind::Gemini => &[
            ("", "Default (auto)"),
            ("pro", "Pro — most capable"),
            ("flash", "Flash — fast"),
            ("flash-lite", "Flash-Lite — fastest"),
        ],
        // the account's models: `cursor-agent models`
        AgentKind::Cursor => &[("", "Default"), ("auto", "Auto")],
        AgentKind::OpenCode => &[
            ("", "Default"),
            ("anthropic/claude-opus-5-5", "Claude Opus 5.5"),
            ("anthropic/claude-sonnet-5-5", "Claude Sonnet 5.5"),
            ("anthropic/claude-haiku-5-5", "Claude Haiku 5.5"),
        ],
        AgentKind::Copilot => &[
            ("", "Default"),
            ("auto", "Auto"),
            ("claude-sonnet-5.5", "Claude Sonnet 5.5"),
            ("claude-opus-5.5", "Claude Opus 5.5"),
            ("gpt-5.4", "GPT-5.4"),
        ],
        AgentKind::Amp => &[
            ("", "Default"),
            ("anthropic/claude-opus-5-5", "Claude Opus 5.5"),
            ("anthropic/claude-sonnet-5-5", "Claude Sonnet 5.5"),
            ("anthropic/claude-haiku-5-5", "Claude Haiku 5.5"),
        ],
        AgentKind::Aider => &[
            ("", "Default"),
            ("sonnet", "Sonnet"),
            ("opus", "Opus"),
            ("haiku", "Haiku"),
            ("gemini", "Gemini Pro"),
        ],
        AgentKind::Custom(_) => &[("", "Default")],
    }
}

/// A separate account / configuration of an agent CLI (its own config folder).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub name: String,
    pub kind: AgentKind,
    pub dir: PathBuf,
    /// New chats of its agent use it when none is picked (one per agent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

impl Profile {
    /// The variable each CLI reads its config folder from ("" = it has none, no profiles).
    pub fn env_var(kind: AgentKind) -> &'static str {
        crate::agents::clis::config_env(kind)
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let var = Self::env_var(self.kind);
        if var.is_empty() {
            return Vec::new();
        }
        vec![(var.to_string(), self.dir.display().to_string())]
    }

    /// Where a new profile's folder goes by default.
    pub fn default_dir(kind: AgentKind, name: &str) -> PathBuf {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        eframe::storage_dir(crate::DATA_DIR)
            .unwrap_or_else(std::env::temp_dir)
            .join("profiles")
            .join(format!(
                "{}-{}",
                kind.name().to_lowercase().replace(' ', "-"),
                safe
            ))
    }
}

/// Lines starting with `@` that point at files: `@src/main.rs` etc. (for the attach picker).
pub fn tracked_files(worktree: &std::path::Path) -> Vec<String> {
    let mut c = std::process::Command::new("git");
    c.args(["ls-files", "-co", "--exclude-standard"])
        .current_dir(worktree)
        .stdin(std::process::Stdio::null());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    c.output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// `@path` mention, quoted when the path has spaces.
pub fn mention(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_point_each_cli_at_its_folder() {
        let p = Profile {
            name: "work".into(),
            kind: AgentKind::Claude,
            dir: PathBuf::from("/x/claude-work"),
            default: false,
        };
        // saved before profiles had a default
        let old: Profile =
            serde_json::from_str(r#"{"name":"w","kind":"Claude","dir":"/x"}"#).unwrap();
        assert!(!old.default);
        assert_eq!(
            p.env(),
            [(
                "CLAUDE_CONFIG_DIR".to_string(),
                "/x/claude-work".to_string()
            )]
        );
        assert_eq!(Profile::env_var(AgentKind::Codex), "CODEX_HOME");
        assert!(Profile::default_dir(AgentKind::Claude, "my work").ends_with("claude-code-my-work"));
    }

    #[test]
    fn mentions() {
        assert_eq!(mention("src/a.rs"), "@src/a.rs");
        assert_eq!(mention("docs/my file.md"), "@\"docs/my file.md\"");
        assert!(builtin().iter().any(|s| s.name == "Write tests"));
    }
}
