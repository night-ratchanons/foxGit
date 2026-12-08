# compare-browse — notes for the integrator

Compare commits / branches / tags, restore or save a file at a commit, browse the repository at
a commit.

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Compare** (History commit menu → "Compare with…" / "Compare with <branch>", ⌘/Ctrl-click two
  commits → **Compare these two**, branch and tag menus → "Compare with <current branch>" /
  "Compare with…", ⌘K → "Compare branches or commits…"): a window with A and B pickers
  (branches, remote branches, tags, recent commits, fuzzy search, or type any SHA / `HEAD~2`),
  ⇄ swap and two tabs. **Files**: what B changed since it split from A (three-dot, like a pull
  request) or every difference between A and B (two-dot), with +/− counts per file, a filter and
  the diff; right-click a file to restore, open or save A's or B's version. **Commits**: only in
  B / only in A, click one for its files and diff. Computed in the background; big comparisons
  are capped and say so.
- **Restore a file from a commit**: right-click a file of a commit in History (or a commit in
  the file-history window) → **Restore this version to working copy** (`git restore
  --source=<sha> --worktree`, asks first when the file has uncommitted changes), **Restore
  version before this commit** (also brings back a file the commit deleted), **Save this
  version as…** and **Open this version** (a read-only copy in your editor).
- **Browse files at a commit** (commit menu, **Browse files** in the commit details, branch and
  tag menus, Compare): the repository's tree as it was in that commit — folders open lazily,
  filter by path — with a viewer (line numbers, Markdown rendered or as source, binary / too-big
  files by size) and per-file **History**, **Blame** (as of that commit), **Open**, **Save as…**
  and **Restore to working copy**.
- File history and blame can start at any commit ("history at abc1234").

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/compare.rs` | Compare window (`Compare`, one per repo, in `compare::Windows` = the app's Compare + Browse windows, field `FoxGitApp::cb`): A / B pickers (`candidates` from the tab's refs + 400 recent commits, fuzzy `matches` via `palette::score`, typed revisions via `resolve`), `summary` (merge-base, `graph_ahead_behind` counts, `only_in` revwalk push/hide lists ≤ `MAX_COMMITS`), `files` (tree diff old→new with renames + per-file line stats ≤ `MAX_FILES`; old = merge-base for `Mode::SinceSplit` (falls back to A without common history), A for `Mode::Direct`), `file_diff` (one file between two trees → `Repo::to_file_diff`). All on threads (`compare::Job<T>`, reused by Browse). Also the views' menu items: `commit_menu`, `ref_menu`, ⌘/Ctrl-click picks (`toggle_pick`, `picked_bar`, `RepoTab::commit_picks`), `palette_action`. Pure / libgit2 parts unit-tested. |
| `src/restore.rs` | A file at a commit: `blob_at`, `exists_at`, `is_dirty` (status_file), `restore_req` → `Op::RestoreFile` (confirm via `confirm_dialog` when dirty, `to_action` for views of the active tab), `save_as` (rfd), `temp_copy` / `open_version` (read-only copy in `<tmp>/foxgit-versions/<sha>/`), `file_menu` (the right-click menu used by History's commit files, Compare and file history). `Out` = requests of the Compare / Browse / file-history windows (they name their repo, which may not be the active tab), handled in `app/browse_compare.rs`. Unit + integration tests (Thai / space / glob-character path). |
| `src/browse.rs` | Browse window (`Browser`): tree of a commit read lazily (`list_dir`, folders first), path filter over `all_files` (tree walk on a thread, ≤ 500k), viewer (`load_view`: size from the odb header first, > 4 MB not read; text with line numbers virtualized; Markdown via `markdown::show` with a Rendered / Source toggle; binary / link / submodule notes), per-file History / Blame at the commit (`FileHistory::open_at`), Open, Save as…, Restore. Unit-tested. |
| `src/app/browse_compare.rs` | Child of `app.rs`: `open_browse_compare` (`Action::CompareBrowse`), `browse_compare_windows` (draws `cb`, drains `FileHistory::out`, applies `restore::Out` — restores enqueue in the window's repo; a restore over uncommitted work switches to that tab and shows the confirmation), `browse_compare_demo`. |

Changes to existing rows:
- `src/filehist.rs`: add "… as of any commit: `FileHistory::open_at(repo, path, blame, rev)`
  (`file_log_from`, `blame_at`); right-click a commit → `restore::file_menu` (requests go out
  through `FileHistory::out`); `diff_rows` is the shared read-only diff renderer (Compare uses
  it)."
- `src/git.rs`: "`Repo::to_file_diff` turns any libgit2 diff into a `FileDiff` (used by
  `Repo::diff` and Compare)."

Conventions:
- Windows that belong to a repository (Compare, Browse, file history) return `restore::Out`
  requests that name the repo instead of pushing `Action::Run` (which always runs in the active
  tab).
- Several commits picked in History: `RepoTab::commit_picks` (⌘/Ctrl-click; a plain click or
  arrow keys clear it). Actions on several commits should read it.

`FOXGIT_DEMO` values (add to the Testing section list):
`compare:<a>...<b>` (Since they split) / `compare:<a>..<b>` (Directly) / `compare:<a>` (B's
picker open), `comparecommits:<a>...<b>` (Commits tab), `browse:<rev>[:<path>]`, `picks` (two
commits ⌘-clicked: the picked bar), `restoreconfirm:<path>` (the "Overwrite your changes?"
dialog), `histat:<rev>:<path>` / `blameat:<rev>:<path>` (file history / blame as of a commit).

## (c) Limitations / follow-ups

- Save as… / Open write the raw blob: no eol conversion, Git LFS files come out as the pointer
  file (submodule-lfs-clone could smudge through `git cat-file --filters` later).
- Restore is offered only for a file at the same path: in file history, versions from before a
  rename are Save / Open only (git restore can't write `old/path@sha` to `new/path`); in Compare,
  "Restore A's version" is disabled when A has the file under another name.
- Compare doesn't auto-refresh after fetch / new commits (the ⟳ button recomputes); its picker
  list is taken from the tab when the window opens.
- Compare diffs use the shared read-only `filehist::diff_rows` (no word-diff highlight / syntax
  colours yet) — when diff-render adds a read-only renderer with highlighting, swap it in
  `compare::diff_body` and `filehist::diff_rows`.
- Browse shows images as binary (size + Open / Save as…); staging-preview's image preview could
  be reused in `browse::Browser::viewer`.
- Compare of the working copy (uncommitted changes vs a commit) isn't offered.
- No new dependency, no new `Saved` fields.
