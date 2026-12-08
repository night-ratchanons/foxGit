# history-graph — integration notes

Branch `feat/history-graph` (base `bb39734`). Three features: graph filters & branch visibility,
drag a branch onto a branch, commit signatures + signing settings.

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Branch visibility in the graph** (like GitKraken / Fork): hover a branch or tag in the
  sidebar for its 👁 eye to hide it from the graph (hidden ones stay listed, dimmed, with a
  crossed eye); right-click → **Hide / Solo in graph** (only that branch and its upstream) and
  **Pin to the left** (its main line always takes the graph's first lane). A "n hidden — show
  all branches" row brings everything back. Remembered per repository.
- **History filters**: **All branches / Current** (the checked-out branch and its upstream),
  **First-parent** (the main line of each branch), and **Filters** for author (most active
  first, with search), date (last 7 / 30 days, last year, or a since–until range) and path
  (commits that changed a file or folder). The graph stays connected: lines run to the nearest
  shown ancestor, like `git log --graph -- <path>`. Pills under the search box say what's
  filtered ("author: Krit ✕", "path: src ✕" …) with **Clear filters**; the search box works on
  top. Filtering runs with the history loading, never on the UI thread.
- **Drag a branch onto a branch** — in the sidebar (local or remote branches) or the branch
  labels in the graph: **Merge** it in (or "Checkout main and merge feature" when the target
  isn't checked out), **Rebase** it onto the target (checking it out first when needed), or
  **Create pull request** feature → main when the repository is on GitHub (pushed first when
  needed). Same confirmations as the branch menu; a pill follows the pointer while dragging.
- **Commit signatures**: signed commits get a seal next to their SHA in History and a
  **Signature** badge in the commit details — ✔ Verified (green), a good signature from an
  untrusted / unknown key or one that can't be checked (amber), a bad signature or revoked key
  (red); hover for what it means and what to do. Checked with git (GPG, SSH, X.509) in the
  background for the commits on screen.
- **Settings → Commit signing** (this repository or all repositories): Off / GPG / SSH, pick the
  signing key (your GPG secret keys, `~/.ssh/*.pub`), sign commits and tags by default, and for
  SSH the allowed signers file — **Add my key** creates it with your email and key so your own
  SSH signatures show as verified.

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/histfilter.rs` | History filters & branch visibility: `Prefs` (hidden refs, solo, pinned, current-only, first-parent; per repo in `Saved.graph_prefs` through `set_saved` / `saved`), `Filter` = `RepoTab::hist` (+ session author / date / path), `Query` → `load` on the history thread (`RepoTab::start_history_load`): plain query = `Repo::commits`; otherwise a revwalk from the visible refs (`tips`), `simplify_first_parent`, commit filters with parent rewriting to the nearest shown ancestor (`rewrite_parents`, linear), TREESAME path check like `filehist::file_log`; pinned first-parent chain → `graph::layout_pinned`. UI: sidebar `eye` / `ref_menu` / `show_all_row`, History `toolbar` (scope, First-parent, Filters popup) and `pills`. Unit-tested on temp repos. |
| `src/branchdnd.rs` | Drag a branch onto a branch: `row` (sidebar rows, which sense drags) / `badge` (graph labels) record the drop in egui temp data, `overlay` (end of `views::sidebar`) paints the drag pill and the drop menu. `choices` / `label` / `action` are pure (unit-tested): `Op::Merge` / `Op::Rebase` when the right branch is checked out, else `Op::BranchDrop(DropOp::CheckoutMerge / RebaseBranch)`; PR → `Action::CreatePr { head, base }` → `Hub::open_create`. A test drives a real egui pointer drag. |
| `src/signing.rs` | Commit signatures: `verify` (libgit2 `extract_signature` picks signed commits, then `git log --no-walk --format=%H%x00%G?…` — `parse_log`), `SigCache` = `RepoTab::sigs` (thread per batch of visible rows via `want_visible`, cached per commit, cleared when the git config files change), `list_icon` / `detail_row` / `paint_seal`. Settings → Commit signing (`SettingsUi`, `settings_section`) writes through `Op::Signing(SignOp::Apply / AllowSigner)`. Tests: `%G?` parsing, gpg key list parsing, config ops, an SSH-signed commit verified end to end (throw-away `ssh-keygen` key). |

`graph.rs` row: append "`layout_pinned` keeps a pinned first-parent chain in lane 0 (colour 0);
unit-tested."

Key conventions to add:
- History filtering happens in `histfilter::load` on the history thread; views only edit
  `tab.hist` and call `histfilter::apply` / reload. Widgets next to the spinner in the History
  search row need a fixed `scope_id` (the spinner shifts auto ids and would close popups).
- Two `theme::segmented` controls in one `Ui` share widget ids — wrap each in `ui.push_id`.

FOXGIT_DEMO values (debug):
- `graphfilter` (author + last year + path `src` + first-parent), `graphfilter:hidden`,
  `graphfilter:solo`, `graphfilter:pin`, `graphfilter:popup` (Filters popup open).
- `dropmenu[:<branch>]` = the drop menu for dropping `<branch>` (default: first other local
  branch) on the current branch; `dropmenu:drag` = the drag pill.
- `signed` = made-up signatures (verified / untrusted / bad / can't verify) on the first commits.
- `signsettings[:ssh]` = Settings scrolled to Commit signing (SSH mode).

Testing line: `RT_BENCH=/path/to/big/repo cargo test --release bench_filtered_load -- --ignored --nocapture`
times the filtered walks (plain, pinned, current only, first-parent, author, path).

## Shared-file edits (for merging)

- `src/main.rs`: `mod branchdnd;`, `mod histfilter;`, `mod signing;`.
- `src/app.rs`: `use crate::graph::GraphRow` (was `{self, GraphRow}`); `RepoTab` fields `hist`,
  `sigs` (+ init in `RepoTab::open`, `let hist = …` before the literal); `start_history_load`
  closure now calls `crate::histfilter::load(&repo, &query, limit)`; `Action::CreatePr { head,
  base }` + its arm in `apply_actions`; `Saved.graph_prefs` + `set_saved` in `new()` + `saved()`
  in `save()`.
- `src/views.rs`: `side_row` senses `click_and_drag`; `sidebar` (show-all row in BRANCHES, tag
  rows: dim / eye / menu, `branchdnd::overlay` at the end of the panel); `local_branch_row`
  and `remote_folder` leaves (dim, `branchdnd::row`, `histfilter::eye`, `ref_menu`, apply);
  `history_view` (`histfilter::toolbar` in the search row, `histfilter::pills` under it);
  `commit_list` (badge drag zones, `signing::list_icon`, `signing::want_visible`);
  `commit_details` (`signing::detail_row` in the meta grid).
- `src/git.rs`: `Op::BranchDrop(DropOp)`, `Op::Signing(SignOp)` — one line each in the enum,
  `title()` and `run()`.
- `src/app/settings.rs`: `SettingsState.signing` + one call before "GitHub accounts…".
- `src/app/commands.rs`: `demo_hook` arms `graphfilter`, `dropmenu`, `signed`, `signsettings`.
- `src/graph.rs`: `layout` now wraps `layout_pinned`; `first_free(…, from)` /
  `first_free_except(…, from)` gained a `from` argument.
- `src/hub.rs`: `title_from_branch` is `pub(crate)`.

For **branch-workflow** (merge options dialog): the drop menu's plain merge goes through
`branchdnd::action(Choice::Merge { checkout: false }, …)` → `Dialog::Confirm { op: Op::Merge }`,
exactly like the branch menu; switch that one function to the new dialog.

No new dependencies.

## (c) Limitations / follow-ups

- Hiding a local branch doesn't hide its remote-tracking branch (and vice versa) — like
  GitKraken, each ref has its own eye; a tag on a hidden branch keeps its commits visible until
  the tag is hidden too. No "hide all of origin" / "hide all tags" yet.
- Author filter matches one author (name or email, whole, case-insensitive); the list comes from
  the loaded commits. Date filters use the author date (what the list shows). The path filter
  doesn't follow renames (like `git log -- path`; the file history window does).
- With commit filters, a big repository may walk up to 300 000 commits on the history thread
  (seconds, with the spinner); the date filter stops early (1 000 older commits in a row).
- Dragging doesn't auto-scroll the sidebar; drops on a badge in the graph only (not on a whole
  commit row). Rebasing a branch checked out in another worktree fails with git's message.
- Signatures: verification needs `gpg` / `ssh-keygen` on the login PATH; the cache is cleared
  when `.git/config`, `~/.gitconfig` or `~/.config/git/config` change, or with ↻ — not when a
  key is imported into gpg in a terminal (use ↻). X.509 (gpgsm) is shown but untested. Signing
  settings need an open repository (also for the global scope, the command runs there).
- Palette commands for the filters (Show all branches, First-parent …) are not added (palette.rs
  is shared) — easy follow-up.

## Screenshots (debug, `scripts/demo-repos.sh` repos)

`/tmp/fg-history-graph-hidden.png`, `-solo.png`, `-pin.png`, `-filters.png`, `-popup.png`,
`-dropmenu.png`, `-dragpreview.png`, `-signed.png`, `-signsettings.png`, `-light.png` (light
theme with hidden branches + signatures).
