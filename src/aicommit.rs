//! "✨ Write message": Claude Code (`claude -p`) writes a commit message from the staged diff,
//! in the style of the repository's recent commits.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_DIFF: usize = 60_000;
const TIMEOUT: Duration = Duration::from_secs(120);

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.args(args).current_dir(dir).stdin(Stdio::null());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    let o = c.output().map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Cut `s` to at most `max` bytes on a char boundary (with a marker when cut).
pub fn cut_text(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}\n… (cut)", cut(s, max))
    }
}

/// Cut `s` to at most `max` bytes on a char boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

pub fn prompt(stat: &str, diff: &str, recent: &str) -> String {
    let truncated = diff.len() > MAX_DIFF;
    format!(
        "Write a git commit message for the staged changes below.\n\
         Match the style and language of this repository's recent commit subjects:\n{recent}\n\
         Rules: a summary line under 72 characters in the imperative mood; if the change needs it, \
         a blank line and a short body explaining what and why. Output ONLY the commit message — \
         no code fences, no quotes, no preamble.\n\n\
         Files:\n{stat}\nDiff{}:\n{}",
        if truncated { " (truncated)" } else { "" },
        cut(diff, MAX_DIFF)
    )
}

/// Strip what models sometimes wrap around the message.
pub fn clean(out: &str) -> String {
    let mut t = out.trim();
    if let Some(rest) = t.strip_prefix("```") {
        // drop the fence line (``` or ```text)
        t = rest.split_once('\n').map(|x| x.1).unwrap_or("");
        t = t.trim_end().strip_suffix("```").unwrap_or(t);
    }
    let t = t.trim();
    let t = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t);
    let mut lines: Vec<&str> = t.lines().map(str::trim_end).collect();
    // "Commit message:" style preambles
    if lines.first().is_some_and(|l| {
        l.to_lowercase()
            .trim_end_matches(':')
            .ends_with("commit message")
    }) {
        lines.remove(0);
        while lines.first().is_some_and(|l| l.is_empty()) {
            lines.remove(0);
        }
    }
    lines.join("\n").trim().to_string()
}

pub fn write_message(claude: &Path, dir: &Path) -> Result<String, String> {
    let stat = git(dir, &["diff", "--cached", "--no-color", "--stat"])?;
    if stat.trim().is_empty() {
        return Err("Nothing is staged".into());
    }
    let diff = git(
        dir,
        &["diff", "--cached", "--no-color", "--no-ext-diff", "-U2"],
    )?;
    let recent = git(dir, &["log", "-10", "--format=- %s"]).unwrap_or_default();
    let input = prompt(&stat, &diff, &recent);

    let text = run_claude(claude, dir, input)?;
    let msg = clean(&text);
    if msg.is_empty() {
        Err("Claude Code returned an empty message".into())
    } else {
        Ok(msg)
    }
}

/// Run `claude -p` (fast model) with `input` on stdin; its text answer.
fn run_claude(claude: &Path, dir: &Path, input: String) -> Result<String, String> {
    let mut c = Command::new(claude);
    c.args(["-p", "--output-format", "text", "--model", "haiku"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("Could not start Claude Code: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let mut out = child.stdout.take().ok_or("no stdout")?;
    let mut err = child.stderr.take().ok_or("no stderr")?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Claude Code took too long to answer".into());
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    if !status.success() {
        let why = stderr
            .lines()
            .chain(text.lines())
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        return Err(format!("Claude Code: {why}"));
    }
    Ok(text)
}

/// The first of `names` that is a commit.
fn first_ref(dir: &Path, names: &[String]) -> Option<String> {
    names
        .iter()
        .find(|n| {
            git(
                dir,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{n}^{{commit}}"),
                ],
            )
            .is_ok()
        })
        .cloned()
}

pub fn pr_prompt(commits: &str, stat: &str, diff: &str, template: Option<&str>) -> String {
    let truncated = diff.len() > MAX_DIFF;
    let tpl = match template {
        Some(t) => format!(
            "The repository's pull request template is below. Fill it in: keep its headings and checkboxes, \
             complete what the diff shows, tick only what is clearly done, remove HTML comments.\n<template>\n{t}\n</template>\n\n"
        ),
        None => String::new(),
    };
    format!(
        "Write a GitHub pull request title and description for the changes below.\n\
         Match the language and style of the commit messages. The title is short (under 72 characters), \
         imperative, no trailing period. The description is Markdown: a one-paragraph summary, then the \
         notable changes as bullets, then anything reviewers should check. No marketing words.\n\n{tpl}\
         Answer in exactly this shape and nothing else:\nTitle: <the title>\n---\n<the description>\n\n\
         Commits:\n{commits}\nFiles:\n{stat}\nDiff{}:\n{}",
        if truncated { " (truncated)" } else { "" },
        cut(diff, MAX_DIFF)
    )
}

/// `Title: …` / `---` / description.
pub fn parse_pr(out: &str) -> Option<(String, String)> {
    let t = clean(out);
    let mut lines = t.lines();
    let first = lines.by_ref().find(|l| !l.trim().is_empty())?;
    let title = first
        .trim()
        .strip_prefix("Title:")
        .or_else(|| first.trim().strip_prefix("title:"))
        .unwrap_or(first)
        .trim()
        .trim_matches('"')
        .to_string();
    let rest: Vec<&str> = lines.collect();
    let body_start = rest
        .iter()
        .position(|l| l.trim() == "---")
        .map(|i| i + 1)
        .unwrap_or(0);
    let body = rest[body_start..].join("\n").trim().to_string();
    (!title.is_empty()).then_some((title, body))
}

/// Claude Code writes the pull request title and description (filling in `template`).
pub fn write_pr(
    claude: &Path,
    dir: &Path,
    base: &[String],
    head: &[String],
    template: Option<&str>,
) -> Result<(String, String), String> {
    let b = first_ref(dir, base).ok_or("can't find the base branch")?;
    let h = first_ref(dir, head).ok_or("can't find the head branch")?;
    let range = format!("{b}...{h}");
    let commits = git(
        dir,
        &[
            "log",
            "--no-color",
            "-50",
            "--format=- %s%n%b",
            &format!("{b}..{h}"),
        ],
    )?;
    let stat = git(dir, &["diff", "--no-color", "--stat", &range])?;
    let diff = git(dir, &["diff", "--no-color", "--no-ext-diff", "-U2", &range])?;
    if stat.trim().is_empty() {
        return Err("Nothing to compare".into());
    }
    let text = run_claude(claude, dir, pr_prompt(&commits, &stat, &diff, template))?;
    parse_pr(&text).ok_or_else(|| "Claude Code's answer didn't have a title".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_fences_quotes_and_preambles() {
        assert_eq!(
            clean("```\nFix crash on start\n```\n"),
            "Fix crash on start"
        );
        assert_eq!(
            clean("```text\nAdd X\n\nBody line\n```"),
            "Add X\n\nBody line"
        );
        assert_eq!(clean("\"Update docs\""), "Update docs");
        assert_eq!(clean("Commit message:\n\nRename foo   \n"), "Rename foo");
        assert_eq!(clean("  แก้บั๊ก login  "), "แก้บั๊ก login");
    }

    #[test]
    fn parses_pull_request_answers() {
        assert_eq!(
            parse_pr("Title: Add hero banner\n---\n## What changed\n\n- banner\n").unwrap(),
            (
                "Add hero banner".into(),
                "## What changed\n\n- banner".into()
            )
        );
        assert_eq!(
            parse_pr("```\nTitle: \"Fix\"\n---\nBody\n```").unwrap(),
            ("Fix".into(), "Body".into())
        );
        assert!(parse_pr("   ").is_none());
        assert!(pr_prompt("- a", "x | 1", "diff", Some("## T"))
            .contains("<template>\n## T\n</template>"));
    }

    #[test]
    #[cfg(unix)]
    fn writes_a_pull_request_with_a_fake_claude() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let g = |args: &[&str]| {
            let ok = Command::new("git")
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "base"]);
        g(&["checkout", "-q", "-b", "feature/x"]);
        std::fs::write(d.join("b.txt"), "b\n").unwrap();
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "Add b"]);
        // a fake claude: checks it got the diff and the template, answers in the asked shape
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(
            &exe,
            "#!/bin/sh\nin=$(cat)\ncase \"$in\" in *b.txt*'<template>'*) ;; *'<template>'*b.txt*) ;; *) echo missing >&2; exit 1;; esac\nprintf 'Title: Add b file\\n---\\n## What\\n\\n- adds b\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (title, body) = write_pr(
            &exe,
            d,
            &["origin/main".into(), "main".into()],
            &["feature/x".into()],
            Some("## What"),
        )
        .unwrap();
        assert_eq!(title, "Add b file");
        assert_eq!(body, "## What\n\n- adds b");
    }

    #[test]
    fn prompt_truncates_on_a_char_boundary() {
        let diff = "ก".repeat(MAX_DIFF); // 3 bytes each
        let p = prompt("a | 1 +", &diff, "- x");
        assert!(p.contains("(truncated)"));
        assert!(p.len() < MAX_DIFF + 2000);
    }
}
