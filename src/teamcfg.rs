//! Team rules from `.foxgit.yml` (or `.foxgit/config.yml`) in the repository, so everyone on the
//! team gets the same: protected branches (the commit / push guard asks first, cleanup never
//! offers them), a commit message rule (regex + hint, checked live in the commit box and before
//! committing), and pull request defaults (base, reviewers, labels). Pure, unit-tested.
//!
//! ```yaml
//! branches:
//!   protected: [main, "release/*"]
//! commit:
//!   pattern: '^(feat|fix|docs|chore|refactor|test|perf|ci|build)(\(.+\))?!?: .+'
//!   hint: "Conventional Commits: feat: …, fix(ui): …"
//!   max_subject: 72
//! pull_request:
//!   base: develop
//!   reviewers: [mali]
//!   labels: [needs review]
//! ```

use std::path::Path;
use yaml_rust2::{Yaml, YamlLoader};

#[derive(Clone, Debug, Default)]
pub struct TeamConfig {
    pub protected: Vec<String>,
    pub commit_pattern: Option<regex::Regex>,
    pub commit_hint: Option<String>,
    pub max_subject: Option<usize>,
    pub pr_base: Option<String>,
    pub pr_reviewers: Vec<String>,
    pub pr_labels: Vec<String>,
    /// Which file it came from (for messages).
    pub file: String,
}

fn strings(y: &Yaml) -> Vec<String> {
    match y {
        Yaml::Array(a) => a.iter().filter_map(scalar).collect(),
        other => scalar(other).into_iter().collect(),
    }
}

fn scalar(y: &Yaml) -> Option<String> {
    match y {
        Yaml::String(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Real(r) => Some(r.clone()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn parse(text: &str, file: &str) -> Result<TeamConfig, String> {
    let docs = YamlLoader::load_from_str(text).map_err(|e| format!("{file}: {e}"))?;
    let Some(doc) = docs.first() else {
        return Ok(TeamConfig {
            file: file.into(),
            ..Default::default()
        });
    };
    let commit = &doc["commit"];
    let pattern = match scalar(&commit["pattern"]) {
        Some(p) => Some(
            regex::Regex::new(&p)
                .map_err(|e| format!("{file}: commit.pattern isn't valid: {e}"))?,
        ),
        None => None,
    };
    let pr = &doc["pull_request"];
    Ok(TeamConfig {
        protected: strings(&doc["branches"]["protected"]),
        commit_pattern: pattern,
        commit_hint: scalar(&commit["hint"]),
        max_subject: commit["max_subject"].as_i64().map(|n| n.max(1) as usize),
        pr_base: scalar(&pr["base"]),
        pr_reviewers: strings(&pr["reviewers"]),
        pr_labels: strings(&pr["labels"]),
        file: file.into(),
    })
}

/// The repository's team config, if it has one (`Err` = it's there but broken).
pub fn load(root: &Path) -> Option<Result<TeamConfig, String>> {
    for name in [".foxgit.yml", ".foxgit.yaml", ".foxgit/config.yml"] {
        if let Ok(text) = std::fs::read_to_string(root.join(name)) {
            return Some(parse(&text, name));
        }
    }
    None
}

impl TeamConfig {
    /// What's wrong with a commit message under the team's rule, if anything.
    pub fn check_message(&self, msg: &str) -> Option<String> {
        let subject = msg.lines().next().unwrap_or("").trim_end();
        if subject.is_empty() {
            return None;
        }
        if let Some(re) = &self.commit_pattern {
            if !re.is_match(subject) {
                return Some(match &self.commit_hint {
                    Some(h) => format!("Team rule ({}): {h}", self.file),
                    None => format!("The subject doesn't match the team rule in {}", self.file),
                });
            }
        }
        if let Some(max) = self.max_subject {
            let n = subject.chars().count();
            if n > max {
                return Some(format!(
                    "Subject is {n} characters — the team keeps it under {max} ({})",
                    self.file
                ));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
branches:
  protected: [main, "release/*"]
commit:
  pattern: '^(feat|fix|docs|chore)(\(.+\))?!?: .+'
  hint: "Conventional Commits: feat: …, fix(ui): …"
  max_subject: 50
pull_request:
  base: develop
  reviewers: [mali, krit]
  labels: needs review
"#;

    #[test]
    fn reads_the_team_file() {
        let c = parse(SAMPLE, ".foxgit.yml").unwrap();
        assert_eq!(c.protected, ["main", "release/*"]);
        assert_eq!(c.pr_base.as_deref(), Some("develop"));
        assert_eq!(c.pr_reviewers, ["mali", "krit"]);
        assert_eq!(c.pr_labels, ["needs review"]);
        assert_eq!(c.check_message("feat(login): remember me\n\nbody"), None);
        assert_eq!(c.check_message("fix!: drop node 16"), None);
        assert!(c
            .check_message("Fixed stuff")
            .unwrap()
            .contains("Conventional Commits"));
        assert!(c
            .check_message("feat: a subject that is much much longer than fifty characters")
            .unwrap()
            .contains("under 50"));
        assert!(parse("commit:\n  pattern: '('\n", "x").is_err());
        assert!(parse("", "x").unwrap().protected.is_empty());
    }
}
