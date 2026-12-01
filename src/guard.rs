//! Commit / push guard: before a commit or a push, look at what's going out for what shouldn't —
//! secrets in added lines (cloud / GitHub / AI / payment keys and tokens, private keys), key and
//! env files, files GitHub rejects (> 100 MB) or warns about (> 50 MB), and a push straight to a
//! protected branch. Findings → a confirm dialog. A line with `foxgit:allow` (or
//! `gitleaks:allow`) is skipped. libgit2 reads only; the matchers are pure and unit-tested.

use git2::{Delta, Diff, DiffOptions, Oid, Repository};

const MB: u64 = 1024 * 1024;
/// Bigger files aren't read for secrets.
const SCAN_MAX: u64 = 2 * MB;
/// Unpushed commits looked at, at most.
const MAX_COMMITS: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub what: String,
    pub path: String,
    pub line: Option<usize>,
    /// GitHub would reject it / it's almost certainly a secret.
    pub severe: bool,
}

impl Finding {
    pub fn text(&self) -> String {
        match self.line {
            Some(l) if !self.path.is_empty() => format!("{} — {}:{l}", self.what, self.path),
            _ if !self.path.is_empty() => format!("{} — {}", self.what, self.path),
            _ => self.what.clone(),
        }
    }
}

// ---------------------------------------------------------------------------- matchers

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Occurrences of `prefix` (not inside a longer word) followed by at least `min` (at most `max`)
/// characters of `set` → the whole token.
fn tokens<'a>(
    line: &'a str,
    prefix: &str,
    set: fn(char) -> bool,
    min: usize,
    max: usize,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = line[from..].find(prefix) {
        let start = from + i;
        from = start + prefix.len();
        if line[..start].chars().next_back().is_some_and(word) {
            continue;
        }
        let rest = &line[start + prefix.len()..];
        let n = rest.chars().take_while(|c| set(*c)).count();
        let after = rest.chars().nth(n);
        if n >= min && n <= max && !after.is_some_and(word) {
            out.push(&line[start..start + prefix.len() + n]);
        }
    }
    out
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}
fn upper_num(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}
fn base64ish(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// `ghp_abcd…` → `ghp_…wxyz` (never show a whole secret).
pub fn mask(token: &str) -> String {
    let keep = token.find(['_', '-']).map_or(4, |i| (i + 1).min(12));
    let tail: String = token
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{}…{tail}", &token[..keep.min(token.len())])
}

/// Secrets on one line → (kind, masked token).
pub fn secrets_in_line(line: &str) -> Vec<(&'static str, String)> {
    if line.contains("foxgit:allow") || line.contains("gitleaks:allow") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut add = |kind: &'static str, found: Vec<&str>| {
        for t in found {
            out.push((kind, mask(t)));
        }
    };
    for p in ["AKIA", "ASIA"] {
        add("AWS access key", tokens(line, p, upper_num, 16, 16));
    }
    for p in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        add("GitHub token", tokens(line, p, alnum, 36, 255));
    }
    add(
        "GitHub token",
        tokens(line, "github_pat_", base64ish, 60, 255),
    );
    add("GitLab token", tokens(line, "glpat-", base64ish, 20, 255));
    add(
        "Anthropic API key",
        tokens(line, "sk-ant-", base64ish, 20, 255),
    );
    add(
        "OpenAI API key",
        tokens(line, "sk-proj-", base64ish, 20, 255),
    );
    if !line.contains("sk-ant-") && !line.contains("sk-proj-") {
        add("OpenAI API key", tokens(line, "sk-", alnum, 32, 255));
    }
    for p in ["sk_live_", "rk_live_"] {
        add("Stripe live key", tokens(line, p, alnum, 16, 255));
    }
    add("Google API key", tokens(line, "AIza", base64ish, 35, 35));
    for p in ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"] {
        add("Slack token", tokens(line, p, base64ish, 10, 255));
    }
    add("npm token", tokens(line, "npm_", alnum, 36, 36));
    if line.contains("https://hooks.slack.com/services/T") {
        out.push((
            "Slack webhook URL",
            "https://hooks.slack.com/services/T…".into(),
        ));
    }
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
        out.push(("Private key", "-----BEGIN … PRIVATE KEY-----".into()));
    }
    let lower = line.to_ascii_lowercase();
    if let Some(i) = lower.find("aws_secret_access_key") {
        let rest = line[i + "aws_secret_access_key".len()..]
            .trim_start_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace())
            .trim_start_matches(['=', ':'])
            .trim_start_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
        let n = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/' || *c == '+')
            .count();
        if n == 40 {
            out.push(("AWS secret key", mask(&rest[..40])));
        }
    }
    out
}

/// A file that usually holds secrets → why.
pub fn sensitive_path(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    if lower == ".env" || (lower.starts_with(".env.") && !lower.ends_with(".example")) {
        let harmless = [".sample", ".template", ".dist", ".defaults", ".schema"];
        if !harmless.iter().any(|h| lower.ends_with(h)) {
            return Some("Environment file (often holds secrets)");
        }
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(&lower.as_str()) {
        return Some("SSH private key");
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if ["pem", "key", "p12", "pfx", "jks", "keystore"].contains(&ext) {
        return Some("Key / certificate file");
    }
    if [
        "credentials.json",
        ".netrc",
        ".pgpass",
        ".htpasswd",
        "terraform.tfstate",
    ]
    .contains(&lower.as_str())
    {
        return Some("Credentials file");
    }
    None
}

/// `main` matches `main`; `release/*` matches `release/1.2`.
pub fn branch_matches(pattern: &str, branch: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => branch.starts_with(prefix),
        None => pattern == branch,
    }
}

fn size_text(n: u64) -> String {
    format!("{:.0} MB", n as f64 / MB as f64)
}

// ---------------------------------------------------------------------------- scanning

fn scan_diff(repo: &Repository, diff: &Diff, out: &mut Vec<Finding>) {
    for (i, delta) in diff.deltas().enumerate() {
        if !matches!(
            delta.status(),
            Delta::Added | Delta::Modified | Delta::Renamed | Delta::Copied | Delta::Typechange
        ) {
            continue;
        }
        let file = delta.new_file();
        let path = file
            .path()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let size = if file.size() > 0 {
            file.size()
        } else {
            repo.find_blob(file.id())
                .map(|b| b.size() as u64)
                .unwrap_or(0)
        };
        if size > 100 * MB {
            out.push(Finding {
                what: format!(
                    "File of {} — GitHub rejects files over 100 MB",
                    size_text(size)
                ),
                path: path.clone(),
                line: None,
                severe: true,
            });
        } else if size > 50 * MB {
            out.push(Finding {
                what: format!("Large file ({}) — consider Git LFS", size_text(size)),
                path: path.clone(),
                line: None,
                severe: false,
            });
        }
        if delta.status() == Delta::Added || delta.status() == Delta::Renamed {
            if let Some(why) = sensitive_path(&path) {
                out.push(Finding {
                    what: why.to_string(),
                    path: path.clone(),
                    line: None,
                    severe: false,
                });
            }
        }
        if size > SCAN_MAX {
            continue;
        }
        let Ok(Some(patch)) = git2::Patch::from_diff(diff, i) else {
            continue;
        };
        for h in 0..patch.num_hunks() {
            let n = patch.num_lines_in_hunk(h).unwrap_or(0);
            for l in 0..n {
                let Ok(line) = patch.line_in_hunk(h, l) else {
                    continue;
                };
                if line.origin() != '+' {
                    continue;
                }
                let text = String::from_utf8_lossy(line.content());
                for (kind, token) in secrets_in_line(&text) {
                    out.push(Finding {
                        what: format!("{kind} ({token})"),
                        path: path.clone(),
                        line: line.new_lineno().map(|n| n as usize),
                        severe: true,
                    });
                }
            }
        }
    }
}

fn opts() -> DiffOptions {
    let mut o = DiffOptions::new();
    o.context_lines(0).ignore_submodules(true);
    o
}

/// What a commit would add: the index vs HEAD.
pub fn scan_staged(repo: &Repository) -> Vec<Finding> {
    let mut out = Vec::new();
    let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let Ok(index) = repo.index() else {
        return out;
    };
    if let Ok(diff) = repo.diff_tree_to_index(head.as_ref(), Some(&index), Some(&mut opts())) {
        scan_diff(repo, &diff, &mut out);
    }
    dedup(out)
}

/// Commits from `tip` that no remote-tracking branch has yet (what a push sends).
pub fn scan_unpushed(repo: &Repository, tip: Oid) -> Vec<Finding> {
    let mut out = Vec::new();
    let Ok(mut walk) = repo.revwalk() else {
        return out;
    };
    if walk.push(tip).is_err() {
        return out;
    }
    if let Ok(refs) = repo.references_glob("refs/remotes/*") {
        for r in refs.flatten() {
            if let Some(t) = r.target() {
                let _ = walk.hide(t);
            }
        }
    }
    for oid in walk.flatten().take(MAX_COMMITS) {
        let Ok(c) = repo.find_commit(oid) else {
            continue;
        };
        let Ok(tree) = c.tree() else {
            continue;
        };
        let parent = c.parent(0).ok().and_then(|p| p.tree().ok());
        if let Ok(diff) = repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut opts())) {
            scan_diff(repo, &diff, &mut out);
        }
    }
    dedup(out)
}

/// Same finding in several commits → once; severe first.
fn dedup(mut v: Vec<Finding>) -> Vec<Finding> {
    let mut seen = std::collections::HashSet::new();
    v.retain(|f| seen.insert((f.what.clone(), f.path.clone())));
    v.sort_by_key(|f| !f.severe);
    v
}

/// The dialog text for findings (at most 12 listed).
pub fn report(findings: &[Finding], action: &str) -> String {
    let mut s = String::new();
    for f in findings.iter().take(12) {
        s.push_str(if f.severe { "⚠ " } else { "• " });
        s.push_str(&f.text());
        s.push('\n');
    }
    if findings.len() > 12 {
        s.push_str(&format!("… and {} more\n", findings.len() - 12));
    }
    s.push_str(&format!(
        "\n{action} anyway? Secrets that reach a remote should be treated as leaked — rotate \
         them. Mark a line with foxgit:allow to skip it."
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_secrets_but_not_lookalikes() {
        let kinds = |l: &str| {
            secrets_in_line(l)
                .into_iter()
                .map(|(k, _)| k)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds("aws_key = \"AKIAIOSFODNN7EXAMPLE\""),
            ["AWS access key"]
        );
        assert_eq!(
            kinds("token: ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
            ["GitHub token"]
        );
        assert_eq!(
            kinds("ANTHROPIC_API_KEY=sk-ant-api03-abcdefghijklmnopqrstuv"),
            ["Anthropic API key"]
        );
        assert_eq!(
            kinds("OPENAI=sk-proj-abcdefghijklmnopqrstuvwx"),
            ["OpenAI API key"]
        );
        assert_eq!(
            kinds("-----BEGIN OPENSSH PRIVATE KEY-----"),
            ["Private key"]
        );
        assert_eq!(
            kinds("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            ["AWS secret key"]
        );
        assert_eq!(
            kinds("url = \"https://hooks.slack.com/services/T000/B000/XXXX\""),
            ["Slack webhook URL"]
        );
        // look-alikes
        assert!(kinds("let task = \"desk-ant-hill\"; // sk-short").is_empty());
        assert!(kinds("XAKIAIOSFODNN7EXAMPLE").is_empty());
        assert!(kinds("ghp_tooShort").is_empty());
        assert!(kinds("key = AKIAIOSFODNN7EXAMPLE # foxgit:allow").is_empty());
        assert_eq!(
            mask("ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
            "ghp_…6789"
        );
    }

    #[test]
    fn protected_patterns() {
        assert!(branch_matches("main", "main"));
        assert!(!branch_matches("main", "main2"));
        assert!(branch_matches("release/*", "release/1.2"));
        assert!(!branch_matches("release/*", "feature/x"));
    }

    #[test]
    fn sensitive_files() {
        assert!(sensitive_path(".env").is_some());
        assert!(sensitive_path("app/.env.production").is_some());
        assert!(sensitive_path(".env.example").is_none());
        assert!(sensitive_path(".env.sample").is_none());
        assert!(sensitive_path("home/.ssh/id_ed25519").is_some());
        assert!(sensitive_path("id_ed25519.pub").is_none());
        assert!(sensitive_path("certs/server.pem").is_some());
        assert!(sensitive_path("src/keyboard.rs").is_none());
    }

    #[test]
    fn scans_staged_and_unpushed() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(d.join("README.md"), "hi\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        // unpushed commit with a token
        std::fs::write(
            d.join("config.js"),
            "const a = 1;\nconst t = 'ghp_abcdefghijklmnopqrstuvwxyz0123456789';\n",
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "config"]);
        // staged .env
        std::fs::write(d.join(".env"), "DEBUG=1\n").unwrap();
        git(&["add", ".env"]);
        let repo = Repository::open(d).unwrap();
        let staged = scan_staged(&repo);
        assert_eq!(staged.len(), 1, "{staged:?}");
        assert_eq!(staged[0].path, ".env");
        let head = repo.head().unwrap().target().unwrap();
        let pushed = scan_unpushed(&repo, head);
        assert_eq!(pushed.len(), 1, "{pushed:?}");
        assert_eq!(pushed[0].path, "config.js");
        assert_eq!(pushed[0].line, Some(2));
        assert!(pushed[0].severe);
        assert!(pushed[0].what.starts_with("GitHub token (ghp_…6789)"));
        assert!(report(&pushed, "Push").contains("config.js:2"));
    }
}
