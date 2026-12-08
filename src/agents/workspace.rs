//! Per-repository workspace setup for agent chats (like Conductor's setup / run scripts):
//! files to copy into each new copy (.env …), a setup command (install dependencies), the
//! command that runs the app, and the test command (Run tests, Auto-test). Every chat gets
//! its own port in `FOXGIT_PORT` so several dev servers can run side by side.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RepoCfg {
    /// Files (relative to the repository) copied into every new agent copy.
    pub copy: Vec<String>,
    pub setup: String,
    pub run: String,
    pub test: String,
}

/// Good defaults: ignored `.env*` files at the top, install with the lockfile's package
/// manager, the dev script, the test script.
pub fn detect(repo: &Path) -> RepoCfg {
    let mut copy = Vec::new();
    if let (Ok(rd), Ok(r)) = (std::fs::read_dir(repo), git2::Repository::open(repo)) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(".env") || n == ".dev.vars")
            .filter(|n| r.status_should_ignore(Path::new(n)).unwrap_or(false))
            .collect();
        names.sort();
        copy = names;
    }
    let tasks = crate::runner::detect(repo);
    let find = |labels: &[&str]| {
        labels
            .iter()
            .find_map(|l| tasks.iter().find(|t| t.label == *l))
            .map(|t| t.command.clone())
            .unwrap_or_default()
    };
    let setup = if repo.join("package.json").exists() {
        format!("{} install", crate::runner::package_manager(repo))
    } else {
        String::new()
    };
    RepoCfg {
        copy,
        setup,
        run: find(&["dev", "start", "serve", "run"]),
        test: find(&["test", "test ./..."]),
    }
}

/// A port of its own for every chat (4100, 4110, …).
pub fn port_for(id: u64) -> u16 {
    4100 + (id % 500) as u16 * 10
}

/// Variables every process of a chat gets (setup, agent, terminals).
pub fn env(repo: &Path, worktree: &Path, id: u64) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![
        ("FOXGIT_ROOT_PATH".into(), repo.display().to_string()),
        ("FOXGIT_WORKSPACE".into(), worktree.display().to_string()),
        ("FOXGIT_PORT".into(), port_for(id).to_string()),
    ];
    // where the agent's hooks report back (hooks.rs)
    v.extend(super::hooks::env(id));
    v
}

/// Copy the configured files from the repository into a fresh copy. Returns what was copied.
pub fn copy_files(repo: &Path, worktree: &Path, files: &[String]) -> Vec<String> {
    let mut done = Vec::new();
    for f in files {
        let rel = f.trim();
        if rel.is_empty() || rel.contains("..") {
            continue;
        }
        let (from, to) = (repo.join(rel), worktree.join(rel));
        if from.is_file() && !to.exists() {
            if let Some(d) = to.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if std::fs::copy(&from, &to).is_ok() {
                done.push(rel.to_string());
            }
        }
    }
    done
}

/// Run a shell command in `dir`; `Ok(tail)` / `Err(tail)` with the last lines of its output.
pub fn run_shell(dir: &Path, cmd: &str, envs: &[(String, String)]) -> Result<String, String> {
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        c
    };
    c.current_dir(dir).stdin(Stdio::null());
    if let Some(p) = crate::shellenv::path() {
        c.env("PATH", p);
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let o = c.output().map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&o.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&o.stderr));
    let tail = tail(&text, 60);
    if o.status.success() {
        Ok(tail)
    } else {
        Err(tail)
    }
}

/// The last `n` non-empty lines.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// What a new copy needs: files to copy and a setup command.
#[derive(Clone, Debug)]
pub struct Setup {
    pub root: PathBuf,
    pub copy: Vec<String>,
    pub cmd: String,
}

impl Setup {
    /// Prepare `worktree`; a line for the chat about what happened.
    pub fn apply(&self, worktree: &Path, envs: &[(String, String)]) -> Result<String, String> {
        let copied = copy_files(&self.root, worktree, &self.copy);
        let mut note = String::new();
        if !copied.is_empty() {
            note.push_str(&format!(
                "Copied {} into the agent's copy. ",
                copied.join(", ")
            ));
        }
        if !self.cmd.trim().is_empty() {
            let t = std::time::Instant::now();
            match run_shell(worktree, &self.cmd, envs) {
                Ok(_) => note.push_str(&format!(
                    "Setup `{}` done in {} s.",
                    self.cmd,
                    t.elapsed().as_secs()
                )),
                Err(out) => return Err(format!("{note}Setup `{}` failed:\n{out}", self.cmd)),
            }
        }
        Ok(note.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detects_defaults_and_prepares_a_copy() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(d)
            .status()
            .unwrap()
            .success());
        fs::write(d.join(".gitignore"), ".env*\nnode_modules\n").unwrap();
        fs::write(d.join(".env"), "SECRET=1\n").unwrap();
        fs::write(d.join(".env.local"), "X=2\n").unwrap();
        fs::write(
            d.join("package.json"),
            r#"{"scripts":{"dev":"vite","test":"vitest"}}"#,
        )
        .unwrap();
        fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        let cfg = detect(d);
        assert_eq!(cfg.copy, [".env", ".env.local"]);
        assert_eq!(cfg.setup, "pnpm install");
        assert_eq!(cfg.run, "pnpm run dev");
        assert_eq!(cfg.test, "pnpm run test");

        let wt = tempfile::tempdir().unwrap();
        let setup = Setup {
            root: d.to_path_buf(),
            copy: cfg.copy.clone(),
            cmd: if cfg!(windows) {
                "echo ok > done.txt".into()
            } else {
                "echo \"$FOXGIT_PORT\" > done.txt".into()
            },
        };
        let envs = env(d, wt.path(), 3);
        let note = setup.apply(wt.path(), &envs).unwrap();
        assert!(note.contains("Copied .env, .env.local"), "{note}");
        assert_eq!(
            fs::read_to_string(wt.path().join(".env")).unwrap(),
            "SECRET=1\n"
        );
        #[cfg(not(windows))]
        assert_eq!(
            fs::read_to_string(wt.path().join("done.txt"))
                .unwrap()
                .trim(),
            "4130"
        );
        let bad = Setup {
            root: d.to_path_buf(),
            copy: vec![],
            cmd: "exit 3".into(),
        };
        assert!(bad.apply(wt.path(), &[]).is_err());
        assert_eq!(port_for(0), 4100);
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
    }
}
