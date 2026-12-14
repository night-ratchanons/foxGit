//! Agent chats for the `foxlayers` CLI (`cli.rs`, answered in `app/remote.rs`): start one without
//! the New chat dialog, list them as JSON.

use super::{AgentKind, Agents, NewTask, StartMode, Status};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// An agent by its program or display name ("claude", "Claude Code", "codex" …).
pub fn kind_by_name(name: &str) -> Option<AgentKind> {
    let n = name.trim();
    AgentKind::ALL
        .into_iter()
        .find(|k| k.program().eq_ignore_ascii_case(n) || k.name().eq_ignore_ascii_case(n))
}

fn status_name(s: Status) -> &'static str {
    match s {
        Status::Running => "running",
        Status::Idle => "idle",
        Status::Failed => "failed",
        Status::Stopped => "stopped",
        Status::Merged => "merged",
    }
}

/// Start a chat on `repo` right away (like New chat → Start). Returns what the CLI prints.
#[allow(clippy::too_many_arguments)]
pub fn start(
    a: &mut Agents,
    repo: &Path,
    repo_name: &str,
    base: &str,
    prompt: &str,
    agent: Option<&str>,
    model: Option<&str>,
    find: impl Fn(AgentKind) -> Option<std::path::PathBuf>,
) -> Result<Value, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("the prompt is empty".into());
    }
    let kind = match agent {
        Some(n) => kind_by_name(n).ok_or_else(|| {
            let names: Vec<&str> = AgentKind::ALL.iter().map(|k| k.program()).collect();
            format!("unknown agent “{n}” — one of: {}", names.join(", "))
        })?,
        None => a.last_kind,
    };
    let exe = find(kind).ok_or_else(|| format!("{} isn't installed", kind.name()))?;
    let id = a.create(
        NewTask {
            here: false,
            repo: repo.to_path_buf(),
            repo_name: repo_name.to_string(),
            base: base.to_string(),
            prompt: prompt.to_string(),
            kind,
            also: Vec::new(),
            copies: 1,
            mode: StartMode::Chat,
            run_commands: true,
            model: model.unwrap_or_default().to_string(),
            plan: false,
            profile: None,
            auto_pr: false,
            installed: Vec::new(),
            focus: false,
            target: None,
        },
        exe,
    );
    let t = a
        .tasks
        .iter()
        .find(|t| t.id == id)
        .ok_or("the chat didn't start")?;
    Ok(json!({
        "id": id,
        "title": t.title,
        "agent": kind.name(),
        "branch": t.branch,
        "base": t.base,
        "worktree": t.worktree.display().to_string(),
    }))
}

/// Every chat, newest first.
pub fn list(a: &Agents) -> Value {
    Value::Array(
        a.tasks
            .iter()
            .rev()
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.title,
                    "status": if t.runner.is_some() { "running" } else { status_name(t.status) },
                    "agent": t.kind.name(),
                    "model": t.model,
                    "repo": t.repo.display().to_string(),
                    "repo_name": t.repo.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    "branch": t.branch,
                    "base": t.base,
                    "worktree": t.worktree.display().to_string(),
                    "changes": {"files": t.changes.0, "commits": t.changes.1},
                    "queued": t.queue.len(),
                    "cost_usd": t.cost,
                })
            })
            .collect(),
    )
}

/// A branch for the next chat started on `repo` whose first message mentions `key` — Linear's
/// `branchName` for "Ask an agent", ClickUp's `cu/<id>-<slug>` with the task links (the New
/// chat dialog may still change the message).
pub struct BranchHint {
    pub repo: PathBuf,
    pub key: String,
    pub branch: String,
    /// ClickUp tasks the chat works on (`tasklinks.rs`).
    pub links: Vec<crate::clickup::Link>,
}

/// `branch` if it's a valid name, made free in `repo` (`-2`, `-3` … when taken).
pub(super) fn hint_branch_name(repo: &Path, branch: &str) -> Option<String> {
    crate::linear::valid_branch(branch).then(|| crate::linear::free_branch(repo, branch))
}

impl Agents {
    pub fn hint_branch(&mut self, repo: &Path, key: &str, branch: &str) {
        self.hint_task(repo, key, branch, Vec::new());
    }

    /// Like [`Agents::hint_branch`], and the chat is linked to these ClickUp tasks.
    pub fn hint_task(
        &mut self,
        repo: &Path,
        key: &str,
        branch: &str,
        links: Vec<crate::clickup::Link>,
    ) {
        self.branch_hint = Some(BranchHint {
            repo: repo.to_path_buf(),
            key: key.to_string(),
            branch: branch.to_string(),
            links,
        });
    }

    /// The hint, when it is for this new chat (used once).
    pub(super) fn take_hint(&mut self, repo: &Path, prompt: &str) -> Option<BranchHint> {
        self.branch_hint
            .take_if(|h| h.repo == repo && !h.key.is_empty() && prompt.contains(&h.key))
    }

    /// The branch for a new chat: the hint's, when it is for this one (and free).
    #[cfg(test)]
    pub(super) fn hinted_branch(&mut self, repo: &Path, prompt: &str) -> Option<String> {
        let h = self.take_hint(repo, prompt)?;
        hint_branch_name(repo, &h.branch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_hint_is_used_once_for_its_issue_only() {
        let t = tempfile::tempdir().unwrap();
        git2::Repository::init(t.path()).unwrap();
        let ctx = eframe::egui::Context::default();
        let mut a = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        a.hint_branch(t.path(), "ENG-12", "mali/eng-12-fix-login");
        assert_eq!(
            a.hinted_branch(Path::new("/elsewhere"), "Resolve ENG-12"),
            None
        );
        assert_eq!(a.hinted_branch(t.path(), "an automation's prompt"), None);
        assert_eq!(
            a.hinted_branch(t.path(), "Resolve Linear issue ENG-12: Fix login")
                .as_deref(),
            Some("mali/eng-12-fix-login")
        );
        assert_eq!(
            a.hinted_branch(t.path(), "Resolve Linear issue ENG-12"),
            None,
            "used up"
        );
        a.hint_branch(t.path(), "ENG-13", "bad branch name");
        assert_eq!(a.hinted_branch(t.path(), "ENG-13"), None);
    }

    #[test]
    fn agents_by_name() {
        assert_eq!(kind_by_name("claude"), Some(AgentKind::Claude));
        assert_eq!(kind_by_name("Claude Code"), Some(AgentKind::Claude));
        assert_eq!(kind_by_name(" CODEX "), Some(AgentKind::Codex));
        assert_eq!(kind_by_name("hermes"), Some(AgentKind::Hermes));
        assert_eq!(kind_by_name("gpt"), None);
    }

    #[test]
    #[cfg(unix)]
    fn starts_and_lists_chats_with_a_fake_agent() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let git = |args: &[&str]| {
            let out = crate::git::run_git(
                r,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                None,
            );
            assert!(out.ok, "{}", out.text);
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(r.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join("claude");
        std::fs::write(&exe, "#!/bin/sh\nIFS= read -r line\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = eframe::egui::Context::default();
        let mut a = Agents::new(
            &ctx,
            Vec::new(),
            None,
            Vec::new(),
            Vec::new(),
            Default::default(),
            Vec::new(),
        );
        let wt = tempfile::tempdir().unwrap();
        a.worktree_root = wt.path().to_path_buf();
        let find = |_: AgentKind| Some(exe.clone());
        assert!(start(&mut a, r, "demo", "main", "  ", None, None, find).is_err());
        assert!(
            start(&mut a, r, "demo", "main", "x", Some("gpt"), None, find)
                .unwrap_err()
                .contains("one of: claude")
        );
        assert!(start(&mut a, r, "demo", "main", "x", None, None, |_| None)
            .unwrap_err()
            .contains("isn't installed"));
        let v = start(
            &mut a,
            r,
            "demo",
            "main",
            "Fix the login",
            Some("claude"),
            Some("opus"),
            find,
        )
        .unwrap();
        assert_eq!(v["agent"], "Claude Code");
        assert!(v["branch"]
            .as_str()
            .unwrap()
            .starts_with("agent/fix-the-login"));
        let l = list(&a);
        assert_eq!(l[0]["id"], v["id"]);
        assert_eq!(l[0]["model"], "opus");
        assert_eq!(l[0]["status"], "running");
        for _ in 0..400 {
            a.poll();
            if !a.any_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(list(&a)[0]["status"], "idle");
    }
}
