//! Working-copy tools: stash done properly, `.gitignore` helpers, patches, custom actions and the
//! commit box extras. Pure logic and widgets live in the child modules; the parts that need the
//! app's state are in `app/workcopy.rs`. Views reach this package through [`WcAction`]s
//! (`Action::Wc`), git writes go through [`WcOp`] (`Op::Wc`).

pub mod actions;
pub mod commitx;
pub mod ignore;
pub mod menus;
pub mod ops;
pub mod patch;
pub mod stash;

pub use commitx::CommitOpts;
pub use ops::WcOp;

/// What a custom action runs on (filled in by the menu it was picked from).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub sha: Option<String>,
    pub branch: Option<String>,
    pub files: Vec<String>,
}

/// Things the views ask this package to do; the app applies them after the frame.
#[derive(Clone, Debug, PartialEq)]
pub enum WcAction {
    /// Open the Stash dialog (picked files of the Changes view are offered).
    StashDialog,
    /// Apply / pop a stash (`--index` = put the staged part back as staged too).
    StashApply {
        index: usize,
        oid: String,
        pop: bool,
        restore_index: bool,
    },
    StashRename {
        index: usize,
        oid: String,
        message: String,
    },
    StashBranch {
        index: usize,
        oid: String,
    },
    StashDrop {
        index: usize,
        oid: String,
    },
    /// `git restore --source=<source> -- <path>` (source = the stash or its untracked part).
    StashRestoreFile {
        source: String,
        path: String,
        label: String,
    },
    /// Add patterns to `.gitignore` (or `.git/info/exclude`), untracking `untrack` first.
    Ignore {
        patterns: Vec<String>,
        exclude: bool,
        untrack: Vec<String>,
    },
    EditGitignore,
    IgnoreTemplates,
    /// `git format-patch` these commits into a folder.
    CreatePatch(Vec<String>),
    /// These commits as an mbox patch on the clipboard.
    CopyPatch(Vec<String>),
    /// A stash (with its untracked part) as a patch on the clipboard.
    CopyStashPatch(String),
    /// The diff of these working-copy files as a patch on the clipboard.
    CopyDiff {
        staged: bool,
        paths: Vec<String>,
    },
    /// Pick a patch file and open the Apply patch window.
    ApplyPatch,
    /// Run the custom action called `name` on `target`.
    RunCustom {
        name: String,
        target: Target,
    },
    /// Open Settings at the custom actions section.
    EditCustomActions,
    /// Edit this repository's commit message template.
    EditTemplate,
}

/// Per-tab state of this package (on `RepoTab::wc`).
#[derive(Default)]
pub struct TabState {
    /// Files of the stash shown in History.
    pub stash: Option<stash::Shown>,
    /// The commit box extras.
    pub commit: commitx::BoxState,
}
