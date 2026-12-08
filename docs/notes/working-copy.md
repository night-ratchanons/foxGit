# working-copy — notes for the integrator

Package: stash, .gitignore helpers, patches, custom actions, commit box extras.
New code lives in `src/wc.rs` + `src/wc/` (pure logic, widgets, `WcOp`) and `src/app/workcopy.rs`
(app side: windows, `WcAction` handling, Repository menu / palette / Settings entries, saved
settings, `FOXGIT_DEMO` states).

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Stash, done properly**: the toolbar's **Stash** opens a dialog with a message, *Include
  untracked files*, *Keep staged changes in the working copy* (`--keep-index`), *Only staged
  changes* (`--staged`, git 2.35+; files with staged *and* unstaged changes are named, since git
  can't split them) and *Only the picked files* when files are ⌘/Shift-picked in Changes.
- **A stash's files and diffs**: click a stash in the sidebar — History shows its changes and,
  separately, the files that were untracked (`stash^3`), with **Apply**, **Pop** and **More ▾**:
  apply / pop *and restore staged* (`--index`), **Create branch from stash…** (`git stash
  branch`), **Rename…**, **Copy as patch**, **Drop…**. Right-click a file → **Restore this file
  from the stash** (asks first when you have changes to it). Stash commands check that
  `stash@{n}` is still the stash you picked, so a list that changed meanwhile never drops the
  wrong one.
- **.gitignore helpers**: right-click an untracked file → **Ignore ▸** this file, all `*.ext`
  files, its folder(s), or the same *only for me* (`.git/info/exclude`); a tracked file →
  **Stop tracking and ignore…** (`git rm --cached` + pattern, confirmed). Special characters are
  escaped and patterns anchored. Repository menu → **Edit .gitignore** (quick edit) and **Add
  .gitignore template…** (Rust, Node, Python, Go, Java/Gradle, Swift/Xcode, Unity, macOS,
  Windows, JetBrains, VS Code — merged without duplicate lines, a heading per template).
- **Patches**: commit menu → **Create patch…** (`git format-patch` of the commit, or it and the
  newer ones up to HEAD, into a folder) and **Copy as patch**; Changes → right-click →
  **Copy diff as patch** (the picked files too, new files and binary changes included).
  Repository menu → **Apply patch…**: pick a `.patch` / `.diff` / mailbox file, see the files it
  touches (+/−) and its commits, apply it to the **working copy**, the **index**, or **as
  commits** (`git am`, optional `--3way`) — checked with `git apply --check` first, the error
  shown in the window. A `git am` that stops on conflicts gets the usual Continue / Abort banner.
- **Custom actions** (Settings → Custom actions, or Repository menu → Custom actions): your own
  shell commands in the commit, file or branch menus, the Repository menu and the command
  palette, with `$REPO $SHA $SHORT_SHA $BRANCH $FILE $FILES $REMOTE` replaced by shell-quoted
  values and `$PROMPT` asking for a value. Output goes to the Git console (background job) or a
  terminal of the Run panel; optional confirmation and refresh. Teams can share actions in
  `.foxgit.yml` (`actions:`).
- **Commit box extras**: the **message template** (git's `commit.template`, or one saved per
  repository: Options ▾ → Message template…) fills an empty box, and its `#` hints are taken out
  when you commit; **✚ Co-author** picks people from the history and adds
  `Co-authored-by:` trailers (no duplicates); a **Conventional Commits** row (type ▾, scope,
  breaking !) when recent commits follow it or the team rule asks for it; **Options ▾** next to
  Commit: *Skip hooks* (`--no-verify`, next commit only), *Sign-off* (`-s`), *Sign this commit*
  (`-S`), *Author…* (`--author`, next commit only).

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/wc.rs` | Working-copy package hub: `WcAction` (what views push, `Action::Wc`), `TabState` (`RepoTab::wc`: shown stash, commit box state), `Target` (what a custom action runs on). |
| `src/wc/ops.rs` | `WcOp` (`Op::Wc`): stash push (untracked / keep-index / staged / paths), apply/pop (`--index`), drop, branch, rename (store again + drop, every index checked against the stash's oid first), restore a file from a stash, merge lines into `.gitignore` / `.git/info/exclude` (+ `git rm --cached`), `format-patch` runs, `git am`, custom action shell commands (`run_shell`: `sh -c` / `cmd /C`, login PATH). Integration tests with real temp repos (`tests::setup` is reused by the other `wc` modules). |
| `src/wc/stash.rs` | Stash dialog, `load` (tracked part = stash vs its base, untracked part = `stash^3`), `details` (History's bottom panel when the selected commit is a stash), menu entries, git version check for `--staged`, message split / compose for Rename. |
| `src/wc/ignore.rs` | Gitignore patterns (escaped, anchored), `merge` without duplicates (blocks, headings kept only when a block adds something), embedded templates. Pure, unit-tested. |
| `src/wc/patch.rs` | `summarize` (files +/−, mailbox commits / subjects; hunk-counted so mail signatures don't count), `diff_only` (what `git apply --recount` gets), `format_patch_runs` (linear chain → one series, else numbered single patches), `commits_to_head`, `working_diff` / `stash_diff` (libgit2 → patch text). |
| `src/wc/actions.rs` | Custom actions: `CustomAction`, `expand` (variables → shell-quoted values; `sh_quote` / `cmd_quote`), `fits` (`$SHA` only in the commit menu, `$FILE(S)` only in the file menu), team actions from `.foxgit.yml` `actions:` (`TeamCache`, re-read when the file changes). |
| `src/wc/commitx.rs` | Commit box extras: `CommitOpts` (`Op::Commit::opts`), trailers (`add_trailer` / `remove_trailer`), Conventional Commits (`parse_conv` / `compose_conv` / `looks_conventional`), template (`load_template`, `final_message`), widgets `before_editor` / `header_buttons` / `options_menu`. |
| `src/wc/menus.rs` | Entries added to shared menus with one call each: `file_menu` (Changes lists), `commit_menu`, `branch_menu`, `stash_row_menu`; custom actions reach the menus through egui temp data (`actions_id`). |
| `src/app/workcopy.rs` | App side: `wc_action`, `wc_windows` (Stash, rename / branch from stash, Apply patch with `git apply --check` on a thread, Create patch, .gitignore templates, message template, custom action prompt / confirm), `wc_frame` (publishes custom actions, syncs the repo's template, clipboard patches made on threads), `wc_repo_menu`, `wc_palette_items`, `wc_settings`, `wc_demo`; `WcSaved` (`Saved::wc`). |

Key conventions to add:

- **Shared menus get one call into `crate::wc::menus`** (file / commit / branch / stash menus);
  keep new working-copy entries there. Custom actions must go through `actions::expand` (never
  paste values into a command line unquoted).
- `Op::Commit` has `opts: crate::wc::CommitOpts` — pass `Default::default()` when building one.
- A stash selected in History (`RepoTab::selected_commit` = stash oid) shows `wc::stash::details`
  instead of the commit details; `RepoTab::poll_history` keeps such a selection.
- `git am` stopping on conflicts is `Sequence::Am` (Continue / Abort banner).

`FOXGIT_DEMO` values (debug builds):
`stash` (Stash dialog; combine with `changes,pick` for picked files), `stashview[:n]` (stash n in
History), `stashrename`, `stashbranch`, `ignoretpl`, `gitignore` (quick edit), `applypatch:<file>`,
`createpatch[:rev]` (default `HEAD~1`), `customactions` (Settings scrolled to Custom actions with
sample actions), `actionprompt` (the `$PROMPT` dialog of a sample action), `commitx` (commit box
with the Conventional Commits row, a co-author and options on).

## (c) Limitations / follow-ups

- **Commits**: everything landed in one commit (the five features share `WcAction`,
  `app/workcopy.rs` and the menu hooks, so separate building commits would have meant
  throw-away intermediate code). The commit body lists the parts.
- Renaming a stash moves it to `stash@{0}` (git has no way to rewrite one reflog entry in place;
  re-storing every entry above it would risk losing stashes if something failed half-way).
- History has no multi-select of commits yet, so **Create patch…** offers "this commit" or "this
  and the newer ones up to HEAD"; `WcAction::CreatePatch(Vec<sha>)` / `CopyPatch(Vec<sha>)`
  already take several commits (linear chains become one numbered series) — a future
  multi-select (compare-browse / history-graph) can call them directly.
- `--staged` with files that have staged *and* unstaged changes is refused up front (git itself
  fails half-way and leaves a stash behind in that case — seen with git 2.50).
- Apply patch in working copy / index mode uses the existing `Op::ApplyPatch` (`--recount`), so
  the bytes go through `patch::diff_only` first (mail signatures / headers after the first hunk
  removed). `--3way` is offered for `git am` only.
- Custom actions in the Git console run as jobs in the queue: a long-running command holds up
  later git jobs — use "Terminal (Run panel)" for those. `$REMOTE` is the branch's upstream
  remote, else `origin`, else the first remote. Windows uses `cmd /C` with `cmd_quote` (`%` can't
  be fully escaped inside quotes for cmd; it's broken out with `^`) — untested on Windows here.
- Team actions are read from `.foxgit.yml` by `wc::actions::team_file` (same file names as
  `teamcfg::load`) rather than by `teamcfg.rs`, to keep `teamcfg.rs` untouched; folding them
  into `TeamConfig` later is easy.
- Co-author picker lists authors of the loaded history only (up to the commit limit).
- The per-repository message template is saved in FoxGit (`Saved::wc.templates`), not in the
  repository; git's `commit.template` (global or repo-local) is honoured when there's none.
- Old `Op::StashSave/StashPop/StashApply/StashDrop` and `Dialog::Stash` were removed (replaced by
  `WcOp` / the Stash dialog); if another branch still uses them, switch to `WcAction::Stash*` /
  `WcOp::Stash*`.
- No new dependencies.

## Screenshots worth a look (from `scripts/demo-repos.sh /tmp/fg-working-copy`)

`/tmp/fg-working-copy-stash.png` (Stash dialog with picked files),
`/tmp/fg-working-copy-stashview.png` (stash with untracked part in History),
`/tmp/fg-working-copy-commitx.png` (commit box extras),
`/tmp/fg-working-copy-template.png` (commit.template prefilled),
`/tmp/fg-working-copy-applypatch.png` (Apply patch, mailbox, check failed),
`/tmp/fg-working-copy-createpatch.png`, `/tmp/fg-working-copy-ignoretpl.png`,
`/tmp/fg-working-copy-customactions.png`, `/tmp/fg-working-copy-actionprompt.png`.
