# branch-workflow — notes for the integrator

Branch / tag / upstream operations, merge options with a conflict pre-check, a worktree manager
and Git Flow. No new dependencies, no new `Saved` fields.

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Branch operations**: right-click a branch → **Rename…** (optionally also on its remote:
  pushes the new name with upstream and deletes the old one, the exact commands shown first),
  **Push** (to its upstream, or with `-u` when it has none), **Set upstream…** / **Unset
  upstream**. Remote branches: **Checkout as local tracking branch**, **Check out as new local
  branch…** (pick the name), **Delete on origin…** (protected branches need an extra tick).
- **Tags**: a click shows the tag's details — annotated message, tagger, date, signature, target
  commit (**Show commit**). Right-click: **Push tag**, **Push all tags**, **Delete on origin…**.
  **New tag** can make lightweight, annotated (with a message) or signed (`-s`) tags and push
  them right away.
- **Merge dialog**: merging opens a dialog instead of merging at once — **Default**, **Create merge
  commit** (`--no-ff`), **Fast-forward only** or **Squash**, an editable message, the exact
  command, and a **conflict pre-check** computed in memory before anything runs: "✔ Merges
  cleanly", "↷ Fast-forward" or "× Conflicts in 2 files: …". A squash leaves the changes staged
  and fills the commit box. Cherry-pick, revert and rebase confirmations show the same check (a
  rebase is replayed commit by commit and says where it would stop).
- **Worktrees**: a WORKTREES section in the sidebar (branch, uncommitted changes, locked,
  missing; agent chats' worktrees folded away), **New worktree…** (an existing branch or a new
  one, folder `../<repo>-<branch>` by default, opened as a tab), **Check out in new worktree…**
  on branches, open in editor / Terminal / file manager, **Lock** / **Unlock**, **Remove** (a
  worktree with uncommitted changes only after a second, explicit confirmation), **Prune**.
  Checking out a branch that another worktree has explains why and offers to open that one.
- **Git Flow** (Repository → Git Flow): **Initialize…** (reads and writes the same settings as
  git-flow AVH), **Start feature / release / hotfix**, **Finish…** — merge, tag, merge back,
  delete, optionally squash, keep the branch or push, every command listed first; no git-flow
  install needed. A **Finish feature** button shows in the toolbar while you're on one. If a merge
  stops on a conflict, a banner tells you how to go on and **Continue finish** does only what's
  left.

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/branchops.rs` | `BranchOp` — the writes of this package behind ONE `Op` variant, `Op::Branch(BranchOp)`: rename (also on the remote: push new with `-u`, delete old; old-first when `a` → `a/b`), set / unset upstream, create tag (lightweight / `-a` / `-s`, message on stdin, optional push), push tag / all tags, delete remote tag, merge with `MergeMode` (`--no-ff` / `--ff-only` / `--squash`, `-m`), worktree add / remove (`--force`) / lock (reason) / unlock / prune, `Flow` (a planned list of git commands). `command_line` (readable quoting for confirmations), `name_problem` (branch / tag name validation incl. `a` vs `a/b` clashes). Integration tests on temp repos + a `file://` bare remote; `tests::setup_with_remote` is reused by the other modules' tests. |
| `src/mergecheck.rs` | Conflict pre-check, nothing written: `merge_commits` / `cherrypick_commit` / `revert_commit` → in-memory index; a rebase is replayed commit by commit with `merge_trees`, its trees going to a **mempack ODB backend** (≤ `REBASE_LIMIT` = 50 commits). `Outcome::text` = the one line; `Pending` runs it on a thread; `line()` paints it. Unit-tested (also that `.git/objects` doesn't grow). |
| `src/branchui.rs` | Branch workflow UI: `local_branch_menu` / `remote_branch_menu` / `tag_menu` (extra context-menu items, called with one line from `views.rs`), `BranchUi` (dialogs: rename, set upstream, check out as, delete remote branch, New tag, Merge, cherry-pick / revert / rebase confirmation with pre-check; tag details window; `worktree` + `gitflow` dialogs delegated), `Open` (= `Action::Branch(Open)`), `After` (= `AfterJob::Branch(After)`), `Out` (what the app applies), `squash_message` (SQUASH_MSG → commit box), shared `modal` / `buttons` / `commands_box` / `hint`. |
| `src/worktree.rs` | Worktree manager: `list` (libgit2: main + linked, branch, locked reason, missing folder, dirty count, agent = `agent/*` branch or under FoxGit's worktrees dir), `Cache` (thread, 15 s TTL, invalidated after every job), WORKTREES `sidebar_section` (list handed over via `ctx` temp data `data_id()` like `github_logins_id`), row menu, New / Lock / Remove / Busy dialogs, `default_folder` (`../<repo>-<branch>`), `checked_out_elsewhere`. Unit-tested. |
| `src/gitflow.rs` | Git Flow natively: `FlowCfg` + `read` (git-flow AVH keys `gitflow.branch.master/develop`, `gitflow.prefix.*`), `init_steps`, `start_steps` (also writes `gitflow.branch.<b>.base`), `finish_steps` (pure: from a `State` — merged already (ancestor or squash-equal, `merged`), tag exists, branch gone, on remote — so a finish stopped on a conflict continues with only what's left), `state` (libgit2), `Flow` (settings cache + `Paused` finishes), `paused_banner`, Init / Start / Finish dialogs. Pure parts + one end-to-end test. |
| `src/app/branchwf.rs` | Glue (child of `app`): `bw_intercept` (every `Op::Merge` → Merge dialog — menus and history-graph's drag & drop meet there; `Confirm` of `CherryPick` / `Revert` / `Rebase` → pre-checked confirmation; `Dialog::NewTag` → the new tag dialog; `Op::Checkout` of a branch another worktree has → explanation), `bw_open`, `bw_windows`, `bw_prepare` (temp data for the sidebar / banner), `bw_after` (squash message, open new worktree, paused finish), `bw_repo_menu` (New worktree…, Git Flow ▸), `bw_toolbar` (Finish feature), `bw_demo`. |

Key conventions to add:

- New branch/tag/worktree/flow writes: a `BranchOp` variant (`title` + `steps`), not a new `Op`
  variant; UI pushes `Action::Run(Op::Branch(…))`, or `Out::Then(op, After::…)` from `branchui`
  when something must happen after the job.
- Anything that merges should push `Action::Run(Op::Merge(x))` or a `Confirm` with `Op::Merge` —
  the app turns it into the Merge dialog (strategy + pre-check). Same for `Confirm` with
  `CherryPick` / `Revert` / `Rebase` (pre-check added).
- Sidebar sections of other modules: `views::plain_section` / `views::plain_row` (`PlainRow`).

FOXGIT_DEMO values (debug builds, `_ if self.bw_demo(k, arg, ctx)` arm in `demo_hook`):
`renamebranch:<b>`, `setupstream:<b>`, `checkoutas:<origin/b>`, `tagdetails:<tag>`,
`newtag[:annotated|signed]`, `deleteremote:<remote/b>`, `mergeopts:<target>[:squash|noff|ffonly|edit]`,
`cherrypick:<rev>`, `revertcheck:<rev>`, `rebasecheck:<rev>`, `squashrun:<branch>` (really
squash-merges — the commit box fills), `worktrees[:agents]`, `newworktree[:<branch>]`,
`removeworktree:<folder next to the repo>`, `lockworktree:<folder>`, `busybranch:<branch>`,
`flowinit`, `flowstart:feature|release|hotfix`, `flowfinish[:<branch>]`, `flowpaused:<branch>`.

Demo setup used for the screenshots (on top of `scripts/demo-repos.sh`, in `shop-api`): upstreams
for main / develop / feature/login, an annotated `v0.3.0`, a conflicting `fix/rate-limit`, linked
worktrees (`shop-api-feature-payment` dirty, `shop-api-develop` locked, `.agents/fix-typo` on
`agent/fix-typo`, `shop-api-old` deleted by hand), and for Git Flow a copy with `gitflow.*` set
and `release/0.4.0`. Worth folding into `demo-repos.sh` later.

## (c) Limitations / follow-ups

- Rename on the remote, Git Flow pushes and tag pushes don't go through the commit / push guard
  (secret scan, protected-branch warning) — only `Op::Push` / `Op::PushTo` do. Delete on remote
  and rename have their own protected-branch warnings.
- Renaming a branch with an open pull request: GitHub closes the PR when the old remote branch is
  deleted (the dialog says so); no automatic PR retargeting.
- Merge pre-check reflects the committed state; uncommitted changes that would block the merge
  are only warned about (git itself stops).
- Rebase pre-check skips merge commits (like `git rebase` without `--rebase-merges`) and
  doesn't detect "already upstream" patches (they show as clean, git would drop them).
- Worktrees: removing doesn't delete the branch (said in the dialog); no "move worktree"; dirty
  counts are refreshed every 15 s / after jobs, but Remove counts again when opened. A linked
  worktree whose main repository is bare isn't supported (FoxGit doesn't support bare repos).
- Git Flow: no `bugfix/` / `support/` start (support prefix is stored only), hotfix finish merges
  into develop even when a release branch exists (AVH would merge into the release branch), no
  `--rebase` before finish, the paused finish is remembered in memory only (after a restart pick
  the branch in Finish… — the plan skips what's done). A branch deleted by a finish that ran
  through is remembered for Undo's "Restore branch" (not when it ended after a Continue finish
  in another tab).
- Not in the command palette yet (would need new `Cmd` variants in the shared `palette.rs`).
