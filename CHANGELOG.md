# Changelog

All notable changes to FoxGit. The release workflow copies the section of the tagged version
into the GitHub Release notes.

## [Unreleased]

### New
- **GitHub Actions** (GitHub mode → Actions, or ⌘K → "Actions"): the repository's workflow runs
  (filter by workflow, branch or text; refreshed while something runs), a run's jobs and steps,
  and each job's log split by step like on github.com — failed step opened at the first error,
  folded groups, colours, find, times, copy. **Re-run** all jobs, failed jobs or one job,
  **Cancel**, **Run workflow** (workflow_dispatch, with a form for the workflow's inputs read from
  its file at the chosen branch), **download artifacts**, and **✨ Fix with agent** — an agent
  chat that starts with the failing step and the end of its log.
- **CI after a push**: FoxGit watches the GitHub Actions runs of what you pushed and tells you
  (a system notification when it's in the background) when CI passes or fails.
- CI checks of a pull request or of a commit in History have **Open**: the run's jobs and log
  inside FoxGit.
- **GitHub inbox** (Projects → Inbox, or 📥 in the toolbar with the number of reviews waiting):
  pull requests waiting for your review, your own open pull requests with CI / review /
  conflict badges, and what's assigned to you — from every repository of every connected
  account. A click opens it in FoxGit when you have the repository (or clone it). A new review
  request shows a notification.
- **Inline review** on a pull request's Files tab: line numbers, review conversations under the
  lines they're about (reply, **Resolve** / Unresolve, resolved ones folded), **＋ comment on any
  line**, outdated comments per file; the Conversation tab lists the unresolved ones.
- **✨ Address review**: an agent works through the unresolved review comments on the pull
  request's own branch, and **Push to #n** puts its commits on the pull request. ✨ Fix with
  agent on a failed CI run works the same way on the run's branch.
- **Releases** (GitHub mode → Releases, or ⌘K → "Releases"): the repository's releases with
  their notes, files (download, copy link, attach, remove) and the commits since the previous
  release. **New release** suggests the next version (patch / minor / major after the last
  release), ✨ **Generate notes** asks GitHub for them (merged pull requests, new contributors),
  **From CHANGELOG.md** takes the version's section (or Unreleased), and it can be a draft, a
  pre-release or the latest. Publishing creates the tag on GitHub and FoxGit fetches it.
- **Stacked pull requests**: pull requests based on another one's branch are listed under it, and
  a pull request in a stack shows the whole chain (main ← #12 ← #13 ← #14) with the branches
  that are behind the one under them. **Restack** rebases the stack (`git rebase
  --update-refs`, uncommitted changes stashed) and force-pushes it with `--force-with-lease`;
  when the pull request under it was squash-merged, **Retarget & restack** points it at the
  default branch and drops the merged commits. It refuses when a local branch is behind its
  remote (a force-push would drop commits). A new pull request from a branch built on another
  open pull request's branch is based on it ("stacked on #12").
- **Commit & push guard**: before a commit or a push FoxGit looks at what's going out — API keys
  and tokens in added lines (AWS, GitHub, GitLab, OpenAI, Anthropic, Google, Slack, Stripe,
  npm, private keys), `.env` / key / credential files, files over 50 MB (GitHub rejects them
  over 100 MB) and pushes straight to a protected branch — and asks first. Secrets are shown
  masked; a line with `foxgit:allow` is skipped. Settings → Safety turns it off or sets the
  protected branches (`main, release/*`).
- **Clean up branches** (Branches → Clean up branches…, or ⌘K): local branches merged into the
  default branch or whose upstream is gone (squash-merged pull requests) are picked; ones with
  no commit for 90 days are listed too, and so are the remote's merged branches (never picked by
  default). One click deletes them. The current, default, protected and agent branches and
  branches checked out in a worktree are never offered.
- **Undo** (⌘Z, Repository → Undo, ⌘K): undoes the last thing — a commit (its changes stay
  staged), an amend, a merge, a rebase, a pull, a reset, a cherry-pick, switching branches, or
  deleting branches — after saying exactly which git command it runs, and warns when the commit
  is already on the remote. **Undo history…** lists everything HEAD went through (the reflog,
  in words) with **Move here** (`reset --keep`, never overwrites uncommitted changes) and **New
  branch here…** to recover lost commits.
- **File history & blame** (History in the diff header): every commit that changed the
  file — following renames — with its diff, and who last changed each line and when (coloured
  by age; click a line for its commit).
- **Interactive rebase** (History → right-click a commit → Interactive rebase…): the commits after
  it, oldest first — reorder them, pick / squash / fixup / drop, and double-click a message to
  reword it — then a real `git rebase -i` runs with that plan (uncommitted changes stashed and
  put back; conflicts stop with Continue / Abort as usual). It asks first when the commits are
  already on the remote.
- **Word-level diff**: inside a changed line, the words that changed are highlighted (removed
  lines paired with the added lines that replace them; works for Thai and other scripts).
- **Live refresh**: FoxGit watches the open project's files — saving in your editor shows up in
  Changes right away, and a commit or checkout made in a terminal refreshes History (ignored
  files such as build output are skipped).
- **Pick several files** in Staged / Unstaged (⌘/Ctrl-click, Shift-click for a range) and stage,
  unstage or discard them together (bar above the list, or right-click).
- **Git console** (📋 in the toolbar, or ⌘K): every git command FoxGit runs with its output —
  per project, failed ones open, filter, copy — and a line to run your own `git …` in the open
  project (↑ for the last one).
- **Conflict radar** (Changes): a warning when files you changed — uncommitted, or committed on
  your branch since the default branch — are also changed by other open pull requests, with
  links to them, so you can talk before it turns into a merge conflict.

## [0.2.0] - 2026-11-27

### Highlights
- **Pull requests inside FoxGit**: list, review, comment, merge, check out, and open new ones on
  a form that fills in like GitHub's (template, reviewers, labels, ✨ AI description).
- **AI agents** (Claude Code, Codex, Hermes) working in their own copies of the repository:
  chat or full terminal, live diff review with comments, checkpoints and rewind, parallel runs
  compared side by side, auto-test and auto pull requests, a Kanban board.
- **Everything in one window**: conflict resolution, a run panel for the project's scripts,
  search in files, a command palette (⌘K), settings, a dashboard of all projects, quick edit,
  single-instance, and CI status on commits.
- **Easier install**: one command installs or updates FoxGit (`install.sh` for macOS / Linux,
  `install.ps1` for Windows; checks SHA-256, no "unidentified developer" prompt on macOS), and a
  Windows **Setup .exe** (no admin needed, Start menu, uninstall in Settings → Apps, optional
  "Open in FoxGit" on the folder right-click menu).
- **Automatic updates**: a new version downloads in the background, is checked (SHA-256, an
  optional minisign signature, and on macOS the code signature / Developer ID team), and installs
  when you quit — or right away with **Restart to update**. Settings → Updates turns it off.
  `FOXGIT_UPDATE_URL` points FoxGit at an in-house mirror.

### New: everything in one window
- **GitHub mode** (new rail button): the repository's **pull requests** and **issues**, open or
  closed, with a filter. A pull request shows its conversation (description, comments, reviews),
  **Files** (the patch of every file) and **Checks** (CI status). Merge (merge commit, squash or
  rebase), **Approve**, **Request changes**, comment, close / reopen, **Checkout** (fetches the
  PR into a local `pr/<number>` branch, also for PRs from forks) and Open on GitHub.
- **New pull request** right from FoxGit: title, description, base branch (GitHub's default
  branch is picked), draft; the branch is pushed first when needed. An agent's **Push & PR** now
  fills in the same form instead of opening the browser. An issue has **Ask an agent**: it
  starts an agent chat with the issue as the task.
- **CI status** of the commit selected in History (✔ / × / running, with links to each check).
- **Conflict resolution**: a conflicted file opens a view with one card per conflict — **Use
  ours**, **Use theirs**, **Both** (either order) or neither — then **Save & mark resolved**;
  or take a whole side, open the file in your editor, or run git's merge tool. The banner says
  what is in progress (merge, rebase, cherry-pick, revert) with **Continue** and **Abort**.
- **Run panel** (toolbar ▶ Run): the project's `package.json` scripts (with pnpm / yarn / bun /
  npm from the lockfile), Cargo, Makefile targets and Go run in terminals docked at the bottom;
  when a dev server prints its `localhost` URL an **Open in browser** button appears.
- **Search mode** (⇧⌘F / Ctrl+Shift+F): find in files with `git grep` (match case, whole word,
  regex, untracked files); a click opens your editor at that line.
- **✨ Write message**: Claude Code writes the commit message from the staged diff, in the
  style of the repository's recent commits.
- **Command palette** (⌘K on macOS, Ctrl+Shift+P): every mode, git action, branch to check out,
  script, project and setting, with fuzzy search.
- **Settings** (⌘, / Ctrl+,): theme, terminal font size, code editor, default agent,
  auto-fetch, and the author name / email of the current repository.
- **Dashboard** (Projects → Dashboard): every open project — branch, ahead/behind, changes,
  conflicts, running scripts and agent chats — with one click to the right place.
- **Quick edit**: fix a working-copy file inside FoxGit (diff header → Edit, ⌘S saves), or ↗ to
  open it in your editor at the first change.
- **One window**: `foxgit <folder>` while FoxGit is running opens the folder as a tab in the
  running window. Folders can also be dropped onto the window.
- System notifications (and a Dock bounce) when an agent finishes or a push / pull / clone
  completes while FoxGit is in the background.

### New: pull requests filled in like on GitHub
- **Open a pull request** looks and fills like GitHub's page: base ← compare branches (from the
  remote's branches, or a local branch that gets pushed first), **✔ Able to merge / × conflicts**
  check, title + description with **Write / Preview**, the repository's **PR template**
  (`.github/pull_request_template.md`, several templates to pick from), the **same suggestions
  as GitHub** (one commit → its subject and body; several → the branch name), **Link issue**
  (`Closes #n`), **Reviewers, Assignees, Labels, Milestone**, **Create draft pull request**, and
  the commits / files changed below.
- **✨ Suggest**: Claude Code writes the title and description from the commits and the diff,
  filling in the template.
- PR and issue conversations render Markdown (headings, lists, task lists, code, tables, links);
  bots' HTML comments are hidden.

### New: AI agents in FoxGit
- Clear zones: an activity rail on the far left switches between **Changes**, **History** and
  **Agents**; each mode has its own sidebar (branches/remotes/tags/stashes, or the agent chats).
- **Agents** → **New chat**: give a task to **Claude Code**, **Codex** or
  **Hermes** (whichever CLIs are installed) and chat with it. Each chat works in its own git
  worktree on an `agent/…` branch, so your folder is never touched.
- Live progress (what it says, files it edits, commands it runs), Stop, and replies at any time —
  messages typed while it's busy wait in a queue; Claude Code and Hermes resume the same session.
- **Review changes** opens the agent's copy as a tab (stage / discard hunks and lines as usual),
  then **Merge into <branch>** (or squash into staged changes) or **Discard**.
- Developer tools per chat (Orca-style): a built-in **Terminal** tab (a real PTY shell in the
  agent's copy, with "Continue in Claude Code / Hermes" to open the agent's own full-screen
  interface on the same session), **Open in Cursor / VS Code / Zed**, **Open in Terminal app**,
  and **Push & PR** (commit, push the branch, then the pull request form).

### New: a bigger Agents workspace
- Every agent chat is a workspace with three tabs: **Chat**, **Changes** (everything the agent
  changed since its base, file by file — select lines, write comments, send them all to the
  agent as one review) and **Terminal** (several terminals in the agent's copy: its own
  full-screen interface, shells, and the project's scripts with Open in browser).
- New chat: **Chat** or **Terminal** mode, pick a **model** and a **profile**, **Plan first**,
  and run the same task on **several agents / several times** at once — they start side by side
  and the **board** compares them (status, changes, cost, last message, Merge / Discard).
- Message box: prompt **chips** (Plan first, Write tests, Review yourself, Explain … plus your
  own from Settings), **@ attach files**, model switch and **Plan mode** per chat.
- Chat menu: Rename, **Retry with another agent**, **Update from <base>** (merge the base's new
  commits into the agent's copy), **Run tests**.
- **Profiles** (Settings → Agent profiles): separate accounts / configs per agent CLI
  (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `HERMES_HOME`), with Sign in….
- Quitting FoxGit stops running agents (the next message resumes the same session).
- Push dialog: pick the local branch, the remote and the remote branch (existing or new) from
  lists; the picked target is used even without "set upstream".

### New: agent workflows from the leading tools
- **Checkpoints** (like Claude Code's /rewind, Cursor and Conductor): before every message the
  agent's copy is snapshotted; hover a message → **↶ Restore files to here** (with Undo). The
  agent is told what was reverted.
- **Fork chat**: a new chat from this one's files right now (and, with Claude Code, the same
  conversation via `--fork-session`) to try another direction.
- **Workspace setup** per repository (like Conductor): files to copy into each copy (`.env` …),
  a setup command (install), a **Run app** command and a test command; every chat gets its own
  `$FOXGIT_PORT`.
- **Auto-test** (like Kiro hooks / Aider): after each turn the tests run; failures go back to
  the agent, up to 3 times.
- **Review with…** (like Bugbot / CodeRabbit): a second agent reads the changes and lists real
  problems; **Send to <agent>** hands them over.
- **Plan → go / parallel**: under a plan, **✔ Approve plan & go**, or **⚡ Run the steps as
  parallel agents** (one chat per step, compared on the board — Kiro's task waves).
- **Board as Kanban** (like Vibe Kanban): To do → Working → Needs you → Review → Done, with
  tasks **saved for later** and started with one click.
- **Auto PR** (like GitHub's coding agent / Jules): when done (and the tests pass), commit, push
  and open a draft pull request; on by default for "Ask an agent" on an issue.
- **Agent instructions**: edit CLAUDE.md / AGENTS.md from the board.
- Agent replies render Markdown.

### Fixes
- Push: the picked remote and branch were ignored unless "set upstream" was ticked; the dialog
  now picks branch, remote and remote branch from lists and always pushes there.
- Quitting FoxGit stops running agents instead of leaving them working unattended.
- Narrow windows: the right side of the toolbar shows icons only, so labels don't overlap.

## [0.1.0] - 2026-11-26

First public release.

### Highlights
- Fast Sourcetree-style Git client for macOS (Apple Silicon + Intel), Windows and Linux.
- Project tabs with branch, change count and ahead/behind at a glance; tabs come back on restart.
- Commit graph with branch / remote / tag badges, search, and resizable columns.
- Branches grouped into folders by their `/` prefix (`feature/…`, `fix/…`), local and remote.
- Stage, unstage and discard whole files, single hunks or individual lines.
- Remotes: add one to a repository created locally (or create a new GitHub repository for it
  in one step), edit its name / URL, remove it; Commit & Push sets the upstream on the first push.
- GitHub accounts: connect one or more with a personal access token (kept in the system
  keychain) and switch between them from the toolbar. HTTPS remotes on github.com use the
  account named in the URL (FoxGit writes it when cloning / creating), otherwise the active one.
- Projects → Remote: every repository each GitHub account can access, grouped by account,
  with one-click Clone.
- New dark theme (default) and a matching light theme.

### Also
- Auto-fetch of all open projects, credential / passphrase prompts, stash, tags, cherry-pick,
  revert, reset, merge, rebase.
- Uses the login shell's `PATH` when started from Finder / a launcher, so git hooks (husky),
  gpg, git-lfs and credential helpers work like in a terminal.
- Warns when Git is not installed, checks for new versions once a day, and keeps a crash log.
