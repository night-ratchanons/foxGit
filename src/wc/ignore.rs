//! `.gitignore` helpers: patterns for a file / extension / folder (special characters escaped,
//! anchored with a leading `/`), merging lines into an existing file without duplicates, and a
//! small set of embedded templates. Pure, unit-tested.

/// Escape a path segment for a gitignore pattern (`*?[]\` and a trailing space / tab).
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    // trailing spaces are dropped by git unless escaped
    let trail = out.len() - out.trim_end_matches([' ', '\t']).len();
    if trail > 0 {
        let keep = out.len() - trail;
        let tail: String = out[keep..].chars().map(|c| format!("\\{c}")).collect();
        out.truncate(keep);
        out.push_str(&tail);
    }
    out
}

/// This exact file, anchored at the repository root: `src/a.txt` → `/src/a.txt`.
pub fn file_pattern(path: &str) -> String {
    format!("/{}", escape(path.trim_start_matches('/')))
}

/// Every file with this file's extension, anywhere: `src/app.log` → `*.log`.
/// `None` for files without one (`Makefile`, `.env`).
pub fn ext_pattern(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() || ext.contains(' ') {
        return None;
    }
    Some(format!("*.{}", escape(ext)))
}

/// The folders a file is in, innermost first, as anchored folder patterns:
/// `a/b/c.txt` → `["/a/b/", "/a/"]`.
pub fn folder_patterns(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut p = path.trim_end_matches('/');
    while let Some((dir, _)) = p.rsplit_once('/') {
        out.push(format!("/{}/", escape(dir)));
        p = dir;
    }
    out
}

/// Merge `lines` into the text of an ignore file. Patterns already there (same line, ignoring
/// surrounding whitespace) are skipped. `lines` is read as blocks separated by blank lines
/// (one per template); a block's comments are kept only when it adds at least one pattern, and
/// a block that starts with a comment gets a blank line before it. Returns the new text and the
/// patterns added.
pub fn merge(existing: &str, lines: &[String]) -> (String, Vec<String>) {
    let have: std::collections::HashSet<&str> = existing
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut added = Vec::new();
    let mut blocks: Vec<Vec<String>> = Vec::new();
    for group in lines.split(|l| l.trim().is_empty()) {
        let mut block = Vec::new();
        let mut new = false;
        for l in group {
            let t = l.trim();
            if t.starts_with('#') {
                block.push(l.trim_end().to_string());
            } else if !have.contains(t) && seen.insert(t.to_string()) {
                new = true;
                block.push(t.to_string());
                added.push(t.to_string());
            }
        }
        if new {
            blocks.push(block);
        }
    }
    if added.is_empty() {
        return (existing.to_string(), added);
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (i, block) in blocks.iter().enumerate() {
        let heading = block.first().is_some_and(|l| l.starts_with('#'));
        if !out.is_empty() && !out.ends_with("\n\n") && (heading || i > 0) {
            out.push('\n');
        }
        for l in block {
            out.push_str(l);
            out.push('\n');
        }
    }
    (out, added)
}

/// The lines of the picked templates, each block headed by a `# <name>` comment.
pub fn template_lines(names: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for name in names {
        let Some((_, text)) = TEMPLATES.iter().find(|(n, _)| n == name) else {
            continue;
        };
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(format!("# {name}"));
        out.extend(text.lines().map(String::from));
    }
    out
}

/// Embedded templates (from github/gitignore, CC0), trimmed to the common entries.
pub const TEMPLATES: &[(&str, &str)] = &[
    (
        "Rust",
        "/target/\n**/*.rs.bk\n*.pdb\n# Cargo.lock is committed for applications; ignore it for libraries:\n# Cargo.lock",
    ),
    (
        "Node",
        "node_modules/\nnpm-debug.log*\nyarn-debug.log*\nyarn-error.log*\npnpm-debug.log*\n.pnpm-store/\n.npm/\n.yarn/cache/\n.eslintcache\n.cache/\ndist/\nbuild/\ncoverage/\n.next/\n.nuxt/\n.output/\n.env\n.env.*\n!.env.example",
    ),
    (
        "Python",
        "__pycache__/\n*.py[cod]\n*.so\n.Python\nbuild/\ndist/\n*.egg-info/\n.eggs/\n.venv/\nvenv/\nenv/\n.pytest_cache/\n.mypy_cache/\n.ruff_cache/\n.coverage\nhtmlcov/\n.ipynb_checkpoints/\n.env",
    ),
    (
        "Go",
        "*.exe\n*.exe~\n*.dll\n*.so\n*.dylib\n*.test\n*.out\ncoverage.*\n/vendor/\ngo.work\ngo.work.sum",
    ),
    (
        "Java/Gradle",
        "*.class\n*.jar\n*.war\n*.ear\n*.log\nhs_err_pid*\n.gradle/\nbuild/\n!gradle/wrapper/gradle-wrapper.jar\nout/\ntarget/\n.kotlin/\nlocal.properties",
    ),
    (
        "Swift/Xcode",
        "xcuserdata/\n*.xcscmblueprint\n*.xccheckout\nDerivedData/\nbuild/\n*.moved-aside\n*.hmap\n*.ipa\n*.dSYM.zip\n*.dSYM\n.build/\n.swiftpm/\nPods/\nCarthage/Build/\nfastlane/report.xml\nfastlane/screenshots/",
    ),
    (
        "Unity",
        "/[Ll]ibrary/\n/[Tt]emp/\n/[Oo]bj/\n/[Bb]uild/\n/[Bb]uilds/\n/[Ll]ogs/\n/[Uu]ser[Ss]ettings/\n/[Mm]emoryCaptures/\n/[Rr]ecordings/\n*.csproj\n*.sln\n*.suo\n*.user\n*.pidb\n*.booproj\n*.svd\n*.pdb\n*.mdb\n*.opendb\n*.VC.db\n*.apk\n*.aab\n*.unitypackage\ncrashlytics-build.properties",
    ),
    (
        "macOS",
        ".DS_Store\n.AppleDouble\n.LSOverride\nIcon\\r\n._*\n.Spotlight-V100\n.Trashes\n.fseventsd\n.DocumentRevisions-V100\n.TemporaryItems",
    ),
    (
        "Windows",
        "Thumbs.db\nThumbs.db:encryptable\nehthumbs.db\nDesktop.ini\n$RECYCLE.BIN/\n*.lnk\n*.stackdump",
    ),
    (
        "JetBrains",
        ".idea/\n*.iml\n*.ipr\n*.iws\nout/\n.fleet/",
    ),
    (
        "VS Code",
        ".vscode/*\n!.vscode/settings.json\n!.vscode/tasks.json\n!.vscode/launch.json\n!.vscode/extensions.json\n*.code-workspace\n.history/",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_escape_and_anchor() {
        assert_eq!(file_pattern("src/a.txt"), "/src/a.txt");
        assert_eq!(file_pattern("#notes.md"), "/#notes.md");
        assert_eq!(file_pattern("!x"), "/!x");
        assert_eq!(file_pattern("a[1]*?.txt"), "/a\\[1\\]\\*\\?.txt");
        assert_eq!(file_pattern("back\\slash"), "/back\\\\slash");
        assert_eq!(file_pattern("trail  "), "/trail\\ \\ ");
        assert_eq!(file_pattern("ไฟล์ ไทย.txt"), "/ไฟล์ ไทย.txt");
        assert_eq!(ext_pattern("src/app.log").as_deref(), Some("*.log"));
        assert_eq!(ext_pattern("a.tar.gz").as_deref(), Some("*.gz"));
        assert_eq!(ext_pattern("Makefile"), None);
        assert_eq!(ext_pattern("dir.d/.env"), None);
        assert_eq!(ext_pattern("x."), None);
        assert_eq!(folder_patterns("a/b/c.txt"), ["/a/b/", "/a/"]);
        assert!(folder_patterns("top.txt").is_empty());
        assert_eq!(folder_patterns("we[ird]/x"), ["/we\\[ird\\]/"]);
    }

    #[test]
    fn merge_skips_duplicates_and_spaces_blocks() {
        let (t, added) = merge("", &["*.log".into()]);
        assert_eq!((t.as_str(), added.len()), ("*.log\n", 1));
        // missing final newline, duplicate, header comment
        let lines: Vec<String> = ["# Node", "node_modules/", "*.log", "dist/", "dist/"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (t, added) = merge("target\n*.log", &lines);
        assert_eq!(t, "target\n*.log\n\n# Node\nnode_modules/\ndist/\n");
        assert_eq!(added, ["node_modules/", "dist/"]);
        // all there already: unchanged, header not repeated
        let (t2, added) = merge(&t, &lines);
        assert_eq!(t2, t);
        assert!(added.is_empty());
        // a commented-out pattern doesn't count as present
        let (t, _) = merge("# *.tmp\n", &["*.tmp".into()]);
        assert_eq!(t, "# *.tmp\n*.tmp\n");
    }

    #[test]
    fn templates_merge_with_headers() {
        let lines = template_lines(&["macOS", "Rust"]);
        assert_eq!(lines[0], "# macOS");
        assert!(lines.contains(&"# Rust".to_string()));
        assert!(lines.contains(&"/target/".to_string()));
        let (t, _) = merge(".DS_Store\n", &lines);
        assert_eq!(t.matches(".DS_Store").count(), 1);
        assert!(t.contains("\n\n# macOS\n.AppleDouble\n"));
        assert!(t.contains("\n# Rust\n/target/\n"));
        assert_eq!(TEMPLATES.len(), 11);
    }
}
