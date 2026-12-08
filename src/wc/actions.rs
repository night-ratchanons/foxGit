//! Custom actions (like Sourcetree's custom actions / Fork's custom commands): a named shell
//! command shown in the commit, file or branch menu, the Repository menu and / or the command
//! palette. Variables are replaced by shell-quoted values before the command runs:
//! `$REPO $SHA $SHORT_SHA $BRANCH $FILE $FILES $REMOTE $PROMPT` (also as `${NAME}`); any other
//! `$NAME` is left for the shell. Global actions are saved with the app; a repository can
//! share its own in the team file (`.foxgit.yml`):
//!
//! ```yaml
//! actions:
//!   - name: Open ticket
//!     command: open "https://jira.example.com/browse/$BRANCH"
//!     where: [branch, palette]
//!   - name: Lint file
//!     command: npx eslint $FILES
//!     where: [file]
//!     terminal: true
//! ```

use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomAction {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub commit_menu: bool,
    #[serde(default)]
    pub file_menu: bool,
    #[serde(default)]
    pub branch_menu: bool,
    #[serde(default)]
    pub repo_menu: bool,
    #[serde(default)]
    pub palette: bool,
    /// Run in a terminal of the Run panel instead of a background job (Git console output).
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub confirm: bool,
    /// Reload the repository after it finished.
    #[serde(default = "yes")]
    pub refresh: bool,
    /// From the repository's team file (not editable in Settings, not saved).
    #[serde(skip)]
    pub team: bool,
}

fn yes() -> bool {
    true
}

impl Default for CustomAction {
    fn default() -> Self {
        CustomAction {
            name: String::new(),
            command: String::new(),
            commit_menu: false,
            file_menu: false,
            branch_menu: false,
            repo_menu: true,
            palette: true,
            terminal: false,
            confirm: false,
            refresh: true,
            team: false,
        }
    }
}

/// Where an action can show up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Commit,
    File,
    Branch,
    Repo,
    Palette,
}

impl CustomAction {
    pub fn shows_in(&self, place: Place) -> bool {
        match place {
            Place::Commit => self.commit_menu,
            Place::File => self.file_menu,
            Place::Branch => self.branch_menu,
            Place::Repo => self.repo_menu,
            Place::Palette => self.palette,
        }
    }

    pub fn places_text(&self) -> String {
        let mut v = Vec::new();
        for (on, name) in [
            (self.commit_menu, "commit"),
            (self.file_menu, "file"),
            (self.branch_menu, "branch"),
            (self.repo_menu, "repository"),
            (self.palette, "palette"),
        ] {
            if on {
                v.push(name);
            }
        }
        if v.is_empty() {
            "nowhere".into()
        } else {
            v.join(" · ")
        }
    }

    /// Shown in `place`: picked there, and the variables it uses have values there (`$SHA` only
    /// in the commit menu, `$FILE` / `$FILES` only in the file menu).
    pub fn fits(&self, place: Place) -> bool {
        let needs_sha = uses(&self.command, "SHA") || uses(&self.command, "SHORT_SHA");
        let needs_files = uses(&self.command, "FILE") || uses(&self.command, "FILES");
        self.shows_in(place)
            && (!needs_sha || place == Place::Commit)
            && (!needs_files || place == Place::File)
    }

    /// Why it won't show in some of the places picked, if so.
    pub fn fit_note(&self) -> Option<&'static str> {
        let needs_sha = uses(&self.command, "SHA") || uses(&self.command, "SHORT_SHA");
        let needs_files = uses(&self.command, "FILE") || uses(&self.command, "FILES");
        match (needs_sha, needs_files) {
            (true, true) => Some("Uses $SHA and $FILE(S): no menu has both, so it shows nowhere"),
            (true, false) => Some("Uses $SHA: shown only in the commit menu"),
            (false, true) => Some("Uses $FILE / $FILES: shown only in the file menu"),
            _ => None,
        }
    }

    /// The command asks for a value when it runs.
    pub fn needs_prompt(&self) -> bool {
        uses(&self.command, "PROMPT")
    }
}

/// The variable values available where an action is run (`None` = not here).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vars {
    pub repo: String,
    pub sha: Option<String>,
    pub branch: Option<String>,
    pub files: Vec<String>,
    pub remote: Option<String>,
    pub prompt: Option<String>,
}

pub const VARIABLES: &[(&str, &str)] = &[
    ("$REPO", "repository folder"),
    ("$SHA", "commit SHA (commit menu)"),
    ("$SHORT_SHA", "short SHA"),
    ("$BRANCH", "branch (branch menu, else the current one)"),
    ("$FILE", "first selected file"),
    ("$FILES", "all selected files"),
    ("$REMOTE", "remote of the branch (else origin)"),
    ("$PROMPT", "asks you for a value"),
];

const NAMES: &[&str] = &[
    "REPO",
    "SHA",
    "SHORT_SHA",
    "BRANCH",
    "FILES",
    "FILE",
    "REMOTE",
    "PROMPT",
];

/// Does `command` use `$name` / `${name}`?
pub fn uses(command: &str, name: &str) -> bool {
    let mut found = false;
    scan(command, |part| {
        if let Part::Var(v) = part {
            found |= v == name;
        }
    });
    found
}

enum Part<'a> {
    Text(&'a str),
    Var(&'a str),
}

/// Split a command into text and known variables. `$NAME` must be a whole word (`$FILES` is
/// not `$FILE` + `S`; `$SHAS` stays for the shell) — `${SHA}x` glues a variable to text.
fn scan<'a>(cmd: &'a str, mut f: impl FnMut(Part<'a>)) {
    let mut rest = cmd;
    while let Some(i) = rest.find('$') {
        let after = &rest[i + 1..];
        let (name, len) = if let Some(inner) = after.strip_prefix('{') {
            match inner.find('}') {
                Some(end) if NAMES.contains(&&inner[..end]) => (Some(&inner[..end]), end + 2),
                _ => (None, 0),
            }
        } else {
            let word_len = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            let word = &after[..word_len];
            match NAMES.iter().find(|n| **n == word) {
                Some(n) => (Some(*n), n.len()),
                None => (None, 0),
            }
        };
        match name {
            Some(n) => {
                f(Part::Text(&rest[..i]));
                f(Part::Var(n));
                rest = &rest[i + 1 + len..];
            }
            None => {
                f(Part::Text(&rest[..i + 1]));
                rest = after;
            }
        }
    }
    f(Part::Text(rest));
}

/// Quote a value for `sh` (single quotes; `'` becomes `'\''`).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote a value for `cmd.exe` (double quotes; `"` doubled, `%` can't be escaped inside quotes
/// so it is broken out with `^`).
pub fn cmd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\"").replace('%', "\"^%\""))
}

pub fn quote(s: &str) -> String {
    if cfg!(windows) {
        cmd_quote(s)
    } else {
        sh_quote(s)
    }
}

/// Replace the variables of `cmd` with quoted values. Errors name a variable that has no value
/// where the action was run (e.g. `$SHA` from the Repository menu).
pub fn expand(cmd: &str, v: &Vars, q: fn(&str) -> String) -> Result<String, String> {
    let mut out = String::new();
    let mut err = None;
    scan(cmd, |part| match part {
        Part::Text(t) => out.push_str(t),
        Part::Var(name) => {
            let value = match name {
                "REPO" => Some(q(&v.repo)),
                "SHA" => v.sha.as_deref().map(q),
                "SHORT_SHA" => v.sha.as_deref().map(|s| q(&s[..7.min(s.len())])),
                "BRANCH" => v.branch.as_deref().map(q),
                "REMOTE" => v.remote.as_deref().map(q),
                "PROMPT" => v.prompt.as_deref().map(q),
                "FILE" => v.files.first().map(|f| q(f)),
                "FILES" => (!v.files.is_empty())
                    .then(|| v.files.iter().map(|f| q(f)).collect::<Vec<_>>().join(" ")),
                _ => None,
            };
            match value {
                Some(s) => out.push_str(&s),
                None => {
                    err.get_or_insert_with(|| missing(name));
                }
            }
        }
    });
    match err {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

fn missing(name: &str) -> String {
    match name {
        "SHA" | "SHORT_SHA" => {
            format!("${name} needs a commit — run this action from a commit's menu")
        }
        "FILE" | "FILES" => format!("${name} needs files — run this action from a file's menu"),
        "BRANCH" => "$BRANCH has no value here (detached HEAD?)".into(),
        "REMOTE" => "$REMOTE has no value — the repository has no remote".into(),
        _ => format!("${name} has no value here"),
    }
}

/// Actions from the team file's `actions:` list.
pub fn parse_team(text: &str) -> Result<Vec<CustomAction>, String> {
    let docs = YamlLoader::load_from_str(text).map_err(|e| e.to_string())?;
    let Some(doc) = docs.first() else {
        return Ok(Vec::new());
    };
    let Yaml::Array(list) = &doc["actions"] else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (i, a) in list.iter().enumerate() {
        let (Some(name), Some(command)) = (a["name"].as_str(), a["command"].as_str()) else {
            return Err(format!("actions[{i}] needs a name and a command"));
        };
        let wheres: Vec<String> = match &a["where"] {
            Yaml::Array(w) => w
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
            Yaml::String(s) => s.split(',').map(|x| x.trim().to_string()).collect(),
            _ => vec!["repository".into(), "palette".into()],
        };
        let has = |n: &[&str]| {
            wheres
                .iter()
                .any(|w| n.contains(&w.to_lowercase().as_str()))
        };
        let flag = |k: &str, default: bool| a[k].as_bool().unwrap_or(default);
        out.push(CustomAction {
            name: name.trim().to_string(),
            command: command.to_string(),
            commit_menu: has(&["commit", "commits"]),
            file_menu: has(&["file", "files"]),
            branch_menu: has(&["branch", "branches"]),
            repo_menu: has(&["repository", "repo"]),
            palette: has(&["palette"]),
            terminal: flag("terminal", false),
            confirm: flag("confirm", false),
            refresh: flag("refresh", true),
            team: true,
        });
    }
    Ok(out)
}

/// The team file of a repository (same names `teamcfg::load` looks for).
pub fn team_file(root: &Path) -> Option<PathBuf> {
    [".foxgit.yml", ".foxgit.yaml", ".foxgit/config.yml"]
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file())
}

/// Team actions of the open repository, re-read when the file changes (checked once a second).
#[derive(Default)]
pub struct TeamCache {
    root: Option<PathBuf>,
    stamp: Option<(PathBuf, std::time::SystemTime)>,
    checked: Option<std::time::Instant>,
    pub actions: Vec<CustomAction>,
    pub error: Option<String>,
}

impl TeamCache {
    pub fn refresh(&mut self, root: &Path) {
        let same_root = self.root.as_deref() == Some(root);
        if same_root && self.checked.is_some_and(|t| t.elapsed().as_secs() < 1) {
            return;
        }
        self.checked = Some(std::time::Instant::now());
        let stamp = team_file(root).and_then(|f| {
            let m = std::fs::metadata(&f).and_then(|m| m.modified()).ok()?;
            Some((f, m))
        });
        if same_root && stamp == self.stamp {
            return;
        }
        self.root = Some(root.to_path_buf());
        self.actions.clear();
        self.error = None;
        if let Some((f, _)) = &stamp {
            match std::fs::read_to_string(f).map_err(|e| e.to_string()) {
                Ok(text) => match parse_team(&text) {
                    Ok(a) => self.actions = a,
                    Err(e) => self.error = Some(format!("{}: {e}", f.display())),
                },
                Err(e) => self.error = Some(e),
            }
        }
        self.stamp = stamp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Vars {
        Vars {
            repo: "/Users/me/my repo".into(),
            sha: Some("0123456789abcdef0123456789abcdef01234567".into()),
            branch: Some("feat/it's".into()),
            files: vec!["src/a b.rs".into(), "ไฟล์ $x.txt".into()],
            remote: Some("origin".into()),
            prompt: None,
        }
    }

    #[test]
    fn expands_and_quotes() {
        let v = vars();
        assert_eq!(
            expand("cd $REPO && git show $SHORT_SHA", &v, sh_quote).unwrap(),
            "cd '/Users/me/my repo' && git show '0123456'"
        );
        assert_eq!(
            expand("echo $BRANCH ${BRANCH}x", &v, sh_quote).unwrap(),
            "echo 'feat/it'\\''s' 'feat/it'\\''s'x"
        );
        assert_eq!(
            expand("lint $FILES; open $FILE", &v, sh_quote).unwrap(),
            "lint 'src/a b.rs' 'ไฟล์ $x.txt'; open 'src/a b.rs'"
        );
        // other $NAMEs are the shell's
        assert_eq!(
            expand("echo $HOME $SHAS $ ${X}", &v, sh_quote).unwrap(),
            "echo $HOME $SHAS $ ${X}"
        );
        assert_eq!(
            expand("push $REMOTE $SHA", &v, sh_quote).unwrap(),
            "push 'origin' '0123456789abcdef0123456789abcdef01234567'"
        );
    }

    #[test]
    fn missing_values_and_prompt() {
        let mut v = vars();
        v.sha = None;
        assert!(expand("git show $SHA", &v, sh_quote)
            .unwrap_err()
            .contains("commit"));
        v.files.clear();
        assert!(expand("x $FILES", &v, sh_quote)
            .unwrap_err()
            .contains("files"));
        let a = CustomAction {
            command: "git tag ${PROMPT}".into(),
            ..Default::default()
        };
        assert!(a.needs_prompt());
        assert!(!CustomAction::default().needs_prompt());
        // $SHA only where there is a commit
        let tag = CustomAction {
            command: "git tag x $SHA".into(),
            commit_menu: true,
            ..Default::default()
        };
        assert!(tag.fits(Place::Commit));
        assert!(!tag.fits(Place::Repo) && !tag.fits(Place::Palette));
        assert!(tag.fit_note().is_some());
        assert!(CustomAction::default().fits(Place::Palette));
        assert!(!CustomAction::default().fits(Place::Commit), "not picked");
        v.prompt = Some("v1.0 \"beta\"".into());
        assert_eq!(
            expand("git tag $PROMPT", &v, sh_quote).unwrap(),
            "git tag 'v1.0 \"beta\"'"
        );
        assert_eq!(
            expand("git tag $PROMPT", &v, cmd_quote).unwrap(),
            "git tag \"v1.0 \"\"beta\"\"\""
        );
        assert_eq!(cmd_quote("100%"), "\"100\"^%\"\"");
    }

    #[test]
    fn team_actions() {
        let a = parse_team(
            "branches:\n  protected: [main]\nactions:\n  - name: Lint\n    command: npx eslint $FILES\n    where: [file, palette]\n    terminal: true\n  - name: Ticket\n    command: open https://x/$BRANCH\n",
        )
        .unwrap();
        assert_eq!(a.len(), 2);
        assert!(a[0].file_menu && a[0].palette && !a[0].repo_menu && a[0].terminal);
        assert!(a[1].repo_menu && a[1].palette && a[1].refresh && a[1].team);
        assert!(parse_team("actions:\n  - name: x\n").is_err());
        assert!(parse_team("commit:\n  pattern: x\n").unwrap().is_empty());
    }

    #[test]
    fn real_shell_gets_the_exact_values() {
        if cfg!(windows) {
            return;
        }
        let v = vars();
        let cmd = expand("printf '%s|' $FILES $BRANCH", &v, sh_quote).unwrap();
        let out = crate::wc::ops::run_shell(Path::new("."), &cmd);
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text, "src/a b.rs|ไฟล์ $x.txt|feat/it's|");
    }
}
