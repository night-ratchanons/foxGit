# rewrite-bisect — integration notes

Branch `feat/rewrite-bisect` (base `bb39734`). Three features: quick history edits (+ commit
multi-select and drag to reorder), Absorb, Bisect.

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Quick history edits** (History → right-click a commit of the current branch): **Edit
  message…**, **Squash into parent** (keeps both messages), **Fixup into parent**, **Move up** /
  **Move down**, **Drop commit…**, and **Squash N selected…** for adjacent commits picked with
  ⌘/Ctrl-click or Shift-click (with a message editor prefilled from their messages). **Drag a
  commit row** to another place of the branch to reorder it. Everything runs as a real `git
  rebase -i` (uncommitted changes stashed and put back; the last commit's message alone is a
  `commit --amend --only`, staged changes stay staged), asks first when the commits are already
  pushed, and ⌘Z undoes it. Merge commits, other branches and commits below the last merge are
  greyed out with the reason.
- **Absorb** (Changes → Staged files → **Absorb…**): each staged change goes into the commit of
  yours that last touched those lines (since the upstream / default branch), like `git absorb`.
  The plan shows every change and its target (untick what should stay staged); changes without
  exactly one such commit stay staged. Applied as fixup commits + an autosquash rebase; if it
  would conflict, nothing changes. ⌘Z undoes it with the changes staged again.
- **Bisect** (History → right-click a commit → **Bisect**): mark a bad and a good commit and
  FoxGit checks out the commits to test — a banner shows the steps left and the commit being
  tested with **Good** / **Bad** / **Skip**, **Run command…** (`git bisect run` with your test
  script, output in the Git console) and **Reset**, then the **first bad commit** with Show.
  History rows are marked bad / good / skipped / testing.

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/rewrite.rs` | Quick history edits from the commit menu: `line` (HEAD's first-parent commits after the last merge, ≤ 300, `pushed_from` by binary search over `undo::on_remote`), `Edit` → `plan` (pure, unit-tested) = `rebase::Row`s → `rebase::todo` → `Op::RebaseInteractive` (`--root` when the root is replayed; HEAD reword = `Op::AmendMessage`; dropping a lone HEAD above a merge = `reset --keep`), `menu` (items + disabled reasons; reads a `MenuCtx` that `prepare` puts in egui temp data each frame), message editor window (`window`), commit drag & drop (`drag_row` per row, `drag_end` after the list, `drop_index`), `commit_click` (generic ⌘/Shift multi-select → `RepoTab::commit_sel`). |
| `src/absorb.rs` | Absorb: `analyze` (thread; zero-context HEAD → index hunks, libgit2 blame with `oldest_commit` = parent of the oldest candidate, `first_parent`), `assign` / `splice` (pure, unit-tested, byte-exact), `Analysis::plan` → `Op::Absorb(Plan)` → `run`: per target a `fixup! <sha>` commit built with plumbing on the index (`read-tree --reset`, `hash-object -w --no-filters`, `update-index -z --index-info`, `write-tree`, `commit-tree --no-gpg-sign`), `update-ref -m "absorb: …"`, index back to everything staged, `rebase -i --autosquash --autostash`; conflict → `rebase --abort` + `reset --soft` + index restored; stale plan refused. Staged-header button `header_button`, plan window `window`. |
| `src/bisect.rs` | Bisect: `read` (BISECT_START / BISECT_TERMS / `refs/bisect/*` → `State`: bad, good, skip, current, left, first_bad, maybe), `Bisect::refresh` (cached per BISECT_LOG mtime/len + HEAD), `banner` (History + Changes; also puts the menu context in egui temp data), `menu` (Bisect submenu), `paint_mark` (row pills), Run command… window. Ops `BisectStart` / `BisectMark` / `BisectReset` / `BisectRun` (`git bisect run sh -c <cmd>`). |

Key conventions:

- **Commit multi-select is generic**: `RepoTab::commit_sel` (click order) + `commit_anchor`; plain
  click clears it, ⌘/Ctrl toggles, Shift picks the visible range (`rewrite::commit_click`); it is
  cleared when HEAD moves. Features working on several commits read it.
- **History edits never bring a second rebase engine**: build `rebase::Row`s and go through
  `rebase::todo` + `Op::RebaseInteractive`. Only HEAD's first-parent line after its last merge is
  editable (`rewrite::line`) — a rebase across a merge would flatten it.
- **Undo after rewrites**: `undo::plan` walks back through `commit …` entries inside a rebase
  (`exec git commit --amend` of a reword) to its `(start)`, and an `absorb:` entry right before a
  rebase's start means "Undo absorb" (`reset --soft` to before the fixups).
- The conflict banner ignores `RepositoryState::Bisect`; `rewrite::blocked` blocks history edits
  and Absorb during a merge / rebase / cherry-pick / revert / bisect.

FOXGIT_DEMO values (add to the Testing section):

- `reword:<rev>` — message editor for that commit; `squashsel:<rev>+<rev>…` — commits picked +
  the squash editor; `commitsel:<rev>+<rev>…` — commits picked only; `rewritemenu:<rev>` — the
  history-edit + Bisect menu items shown open (needs `history`).
- `absorbfake` — the Absorb plan window with made-up hunks; `absorb` — the real plan of the
  staged changes.
- `bisect:<bad>..<good>` / `bisect:<bad>` — **starts a real bisect** in the repository (use the
  demo repos), `bisectreset` ends it; `bisectrun[:<cmd>]` — the Run command… window.
  E.g. `history,bisect:HEAD..v0.1.0` (testing), `history,bisectreset,bisect:HEAD..HEAD~1`
  (found), always finish with `history,bisectreset`.

## (c) Shared files touched (for merging)

- `src/app.rs` — `RepoTab`: new fields `commit_sel`, `commit_anchor`, `rewrite`, `absorb`,
  `bisect` (+ their init in `RepoTab::open`); in `App::ui` the active-tab window block calls
  `crate::rewrite::window`, `crate::absorb::window`, `crate::bisect::window` (just before
  `crate::editor::window`).
- `src/views.rs` — `history_view`: `crate::bisect::banner` + `crate::rewrite::prepare` after the
  conflict banner; `commit_list`: rows `Sense::click_and_drag()`, `selected` also true for
  `commit_sel`, ⌘/Shift-click → `rewrite::commit_click`, plain click clears `commit_sel`,
  `rewrite::drag_row` per row, `rewrite::drag_end` after the list, `bisect::paint_mark` after
  the ref badges; `commit_context_menu`: `rewrite::menu` + `bisect::menu` after "Interactive
  rebase…"; `file_status_view`: `bisect::banner` after the conflict banner and
  `absorb::header_button` in the Staged files header (left of "Unstage all").
- `src/git.rs` — `Op::AmendMessage`, `Op::Absorb`, `Op::BisectStart`, `Op::BisectMark`,
  `Op::BisectReset`, `Op::BisectRun` (title + run arms); `RebaseInteractive` title for
  `--root`; tests `quick_edits_*`, `absorb_*`, `bisect_*` (+ helpers `quick_edit`,
  `by_subject`, `subjects`, `absorb_repo`, `set_lines`, `bisect_repo`, `bisect_state`, `run_ok`).
- `src/undo.rs` — `plan` (commits inside a rebase, absorb rule), `describe` ("absorb" arm), tests.
- `src/conflict.rs` — `banner` returns early for `RepositoryState::Bisect`.
- `src/app/commands.rs` — `demo_hook` arms listed above.
- `src/main.rs` — `mod absorb; mod bisect; mod rewrite;`.

No new dependencies, no new `Saved` fields.

## (d) Limitations / follow-ups

- Drag & drop and the context menu can't be driven by `FOXGIT_DEMO`; drag was checked by the
  pure `drop_index` / `plan` tests, not by a screenshot. There is no keyboard shortcut for
  Move up / down yet.
- Quick edits reach HEAD's first-parent line after its last merge, at most 300 commits; older
  commits → Interactive rebase…. A reword/squash that conflicts stops like any rebase (conflict
  banner: Continue / Abort).
- Absorb: new / deleted / renamed / binary / mode-changed files and non-UTF-8 paths stay staged;
  pure insertions go by the lines around them (both must belong to the same commit). After a
  successful absorb the leftover staged changes are staged again only when the rebased tree is
  the expected one (normally always); `git add -N` entries become untracked. Targets are HEAD's
  commits since the upstream (or since the default branch; without either, the last 10).
- Bisect: `git bisect run` output reaches the Git console when the job ends (not streamed); one
  bisect per repository, terms from `BISECT_TERMS` are honoured but sessions are started with
  the default bad / good words. The "about N steps" estimate is ⌈log2(n+1)⌉ of the commits still
  to tell apart.
- If an absorb's rebase fails and is rolled back, the reflog ends with a `reset`; Undo then
  offers to undo that reset (which would bring the fixup commits back) — use Undo history.
