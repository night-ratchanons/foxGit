# submodule-lfs-clone — integration notes

Package: submodules, Git LFS, advanced clone / sparse checkout / shallow history.
Branch `feat/submodule-lfs-clone` (base `bb39734`).

## (a) CHANGELOG — `### New` bullets for `[Unreleased]`

- **Submodules**: a SUBMODULES section in the sidebar lists each submodule with its state (in
  sync, new commits checked out, not initialized, uncommitted changes inside, missing, staged /
  added / removal staged), the checked-out commit and branch (recorded vs checked out in the
  tooltip). Right-click: **Initialize & update**, **Update to recorded commit**, **Update from
  remote**, **Sync URL**, **Change URL…**, **Open as tab** (or double-click), Open in editor,
  Reveal, **Remove submodule…** (deinit, `git rm` and its copy in `.git/modules`, confirmed).
  **Add submodule…** (URL, folder, branch to follow). Repository → Submodules ▸ updates them all.
- A submodule change in Changes or in a commit shows **"Submodule libs/ui: a1b2c3 → d4e5f6"**
  with the commits in between (or the ones it moved back over) instead of a raw diff, plus
  **Open submodule** and **Update**; staging records the new commit.
- Repositories with submodules that were never initialized show **"N submodules are not
  initialized — Initialize"** (dismissible per repository).
- **Git LFS**: Repository → Git LFS ▸ and a GIT LFS sidebar section (when the repository uses
  LFS) — **Track pattern…** (optionally lockable), Untrack, the tracked patterns of every
  `.gitattributes`, **Fetch** / **Pull LFS objects**, **Install LFS hooks for this repo** when
  the clone isn't set up. **Locks**: who locked which file (`git lfs locks`), **Lock (LFS)** /
  **Unlock** from a file's right-click menu in Changes, Force unlock, clear messages when the
  server has no locking API. Without git-lfs FoxGit explains how to install it.
- An LFS pointer file in a diff shows **"Git LFS object · 12.3 MB · sha256 1a2b…"** (before →
  after) instead of the pointer text, and warns when a changed file would go into Git because
  LFS isn't set up.
- The commit guard's big-file warning offers **Track \*.ext with LFS & stage again**.
- **Clone options** (Clone dialog → Options): branch (picked from the remote's branches),
  **shallow** (last N commits, single branch), **include submodules**, **partial clone**
  (`--filter=blob:none`) and **sparse checkout** of some folders — the dialog shows the
  `git clone` command it will run.
- **Sparse checkout…** (Repository menu, or the "sparse" pill in the status bar): pick the
  folders to check out (top-level folders of the current commit, plus deeper ones), turn it on or
  off. **Fetch full history** for shallow clones. "shallow", "sparse" and "LFS" pills in the
  status bar.
- Command palette: Add submodule, Initialize & update all, Update all from remote, Open
  &lt;submodule&gt;, Git LFS track / patterns & locks / pull, Sparse checkout, Fetch full history.

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/submodule.rs` | Submodules: `list` (libgit2 `submodules()` + `submodule_status` → `SubState` via `classify`, pure + unit-tested; checked-out commit / branch from the submodule's repo), `SubOp` (wrapped by `Op::Submodule`: update [--init/--remote/--recursive], sync, add, set-url, remove = deinit -f + git rm + delete `.git/modules/<name>`), `run_steps` (shared step runner for the three modules), `test_prefix` (`-c protocol.file.allow=always` under `cfg(test)` only), gitlink diffs (`parse_gitlink_diff` on libgit2's `Subproject commit` lines, `summarize` = commits between the two recorded commits in the submodule's repo or `.git/modules/<name>`), UI: SUBMODULES sidebar section, `hint_bar`, `diff_panel`. Integration tests with a super + sub repo over `file://`. |
| `src/lfs.rs` | Git LFS: `lfs_patterns` (.gitattributes `filter=lfs`, quoted patterns, lockable), `info` (all `.gitattributes` of the index, git-lfs on the login PATH, filter config, pre-push hook), `is_tracked` (libgit2 `get_attr`), `parse_pointer` / `pointer_sides` / `human_size`, locks (`fetch_locks` = `git lfs locks --json` on a thread, `parse_locks`, `friendly_error`), `LfsOp` (wrapped by `Op::Lfs`: track / untrack / fetch / pull / install --local / lock / unlock / TrackAndStage), commit-guard offer (`large_staged`, `patterns_for`, `guard_offer`), UI: pointer `diff_panel`, `file_menu` (Lock / Unlock in the Changes lists), GIT LFS sidebar section. Ops that need git-lfs are tested only when it is installed (they print why they skip). |
| `src/sparse.rs` | Advanced clone + sparse / shallow: `CloneOpts` → `clone_args` (pure) → `clone` (the clone job, then `sparse-checkout set`), `ls_remote` / `parse_ls_remote` (branch list for the form), `CloneForm` (the Options part of the Clone dialog, `FoxGitApp::clone_form`), `read` (core.sparseCheckout + `info/sparse-checkout`, `cone_dirs` pure), `top_dirs` (HEAD's tree), `SparseOp` (wrapped by `Op::Sparse`: `set --cone --stdin`, disable, `fetch --unshallow`). |
| `src/repotools.rs` | Per-tab state for the three (`RepoTab::tools: TabTools`): `Snapshot` (submodules, LFS info, shallow, sparse) recomputed on a thread from `RepoTab::reload_fast` and picked up in `FoxGitApp::logic` (`poll`); LFS locks state; `ToolAction` (`Action::Tool`: open a submodule as a tab / show a window) and the windows (Add submodule, Change URL, Track pattern, Git LFS, Install help, Sparse checkout); Repository-menu entries (`repo_menu`), status-bar pills (`status_pills`, clicks go through a `Cell<Option<PillReq>>` because the status bar only has `&RepoTab`), command palette items (`palette_items`, `Cmd::Tool(PaletteCmd)`), dev `demo`. |

Key conventions (add):

- Submodule / LFS / sparse state for the UI comes from `tab.tools.snap` (background thread);
  never call `submodule::list` / `lfs::info` on the UI thread.
- Tests that clone local submodules go through `submodule::test_prefix()` (adds
  `-c protocol.file.allow=always` only under `cfg(test)`); the app keeps git's default.
- A global `git lfs install` without git-lfs on PATH makes `git add` of tracked files fail in
  tests: blank `filter.lfs.*` in the test repo (see `lfs::tests::detects_lfs_in_a_repo`).

FOXGIT_DEMO values (add to the Testing section):

`submodules` (History with the SUBMODULES section), `subdiff[:<path>]` (Changes with a submodule
pointer change selected), `addsub` (Add submodule window), `lfs` (Git LFS window with made-up
locks), `lfs:help`, `lfs:track`, `lfsdiff:<path>` (History, HEAD commit, an LFS pointer diff),
`sparse` (Sparse checkout window), `cloneopts` (Clone dialog with Options open, made-up branch
list, no network), `lfsguard` (the commit guard for the staged files — big files get the LFS
offer). They need a repository with submodules / LFS pointers: see "Demo setup" below.

## (c) Limitations / follow-ups

- **git-lfs was not installed on the development machine**: the LFS ops (track / untrack /
  lock / unlock / install / TrackAndStage) are covered by tests that skip without git-lfs
  (`lfs::tests::track_and_untrack_with_git_lfs`, `guard_track_and_stage_with_git_lfs`); CI
  runners have git-lfs, so they run there. The `git lfs locks --json` shape and the error texts
  of servers without the locking API are from the git-lfs docs, not checked against a live
  server.
- "Discard file…" in the diff header is still offered for a submodule pointer change; it runs
  `git checkout -- <path>`, which doesn't move the submodule (use Update). Hiding it needs a
  small change in diffview.rs's header (left alone to avoid conflicts with diff-render).
- The sidebar shows only the checked-out sha; recorded vs checked out are both in the tooltip
  and in the diff panel.
- Nested submodules are updated (`--recursive`) but only the top level is listed.
- Submodules on local paths / `file://` URLs fail with git's "transport 'file' not allowed"
  (CVE-2022-39253 default); FoxGit adds an explanation to the error but doesn't override it.
- LFS: a lock is only shown on files whose lock list was loaded (auto-loaded quietly for
  repositories with `lockable` patterns, or when the Git LFS window opens). Untrack of a pattern
  from a nested `.gitattributes` runs `git -C <dir> lfs untrack`. No `git lfs migrate` UI.
- Sparse checkout is cone mode only (non-cone patterns are shown read-only and replaced on
  Apply). Per-worktree sparse files of linked worktrees are read from the worktree's gitdir.
- "Fetch full history" keeps a single-branch clone single-branch (no refspec widening).
- The clone form lists branches with `git ls-remote` without a password prompt; "Retry" asks
  again with prompts allowed.

No new dependencies. No new `Saved` fields (the "not initialized" hint dismissal is kept in
egui's persisted memory per repository).

## Shared files touched (for merging)

- `src/main.rs`: `mod lfs; mod repotools; mod sparse; mod submodule;`
- `src/git.rs`: `Op::Submodule`, `Op::Lfs`, `Op::Sparse` (+ `title()` / `run()` arms);
  removed `clone_repo` (replaced by `sparse::clone`).
- `src/app.rs`: `RepoTab::tools` (+ init, `self.tools.refresh` in `reload_fast`),
  `JobKind::Clone { opts }`, `Action::Tool` (+ arm in `apply_actions`), `FoxGitApp::clone_form`
  (+ init; reset at the top of `dialogs`; `CloneForm::ui` in the Clone arm; taken when the
  clone is queued), `crate::lfs::guard_offer` in the `Dialog::Confirm` arm, Repository menu
  (`repotools::repo_menu`), `status_bar` (`repotools::status_pills`), `logic`
  (`tab.tools.poll`), `ui` (`submodule::hint_bar`, `repotools::windows`).
- `src/views.rs`: `SideRow` (+ fields), `side_row`, `section` → `pub(crate)`; sidebar calls
  `submodule::sidebar_section` / `lfs::sidebar_section` after STASHES; `lfs::file_menu` at the
  end of the Staged and Unstaged file context menus.
- `src/diffview.rs`: one hook before the selection bar (`submodule::diff_panel` /
  `lfs::diff_panel`).
- `src/palette.rs`: `Cmd::Tool(repotools::PaletteCmd)`.
- `src/app/commands.rs`: palette items line, `Cmd::Tool` arm, demo arms (`submodules` …,
  `lfsguard`, `cloneopts`).

## Demo setup used for the screenshots

`scripts/demo-repos.sh /tmp/fg-submodule-lfs-clone`, then a copy of shop-api (`store-app`) with
three submodules (one with new commits, one dirty, one deinitialized) and committed LFS pointer
files (`*.psd`, lockable `*.mp4`), a `--depth 1 --sparse` clone of web-app (`shallow-sparse`),
and a landing-page copy with a 60 MB staged file (`big-files`).
