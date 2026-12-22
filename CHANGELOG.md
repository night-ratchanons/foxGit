# Changelog

All notable changes to FoxGit. The release workflow copies the section of the tagged version
into the GitHub Release notes.

## [Unreleased]

## [0.8.0] - 2026-12-22

### Changed
- **Starting a chat feels like a chat.** New chat is an empty chat now: "What should we work
  on?" and one box — type and press Enter (⇧Enter for a new line). Under the text, small chips:
  **+** (a screenshot, start in its terminal, an empty chat, tasks, more options), where it works
  (right here on your branch, or its own copy on a new branch), the agent and model, and Plan.
  Home's Start a task box is the same.
- **The chat gets the room.** The panel on the right (Changes, Files, Preview …) starts closed and
  opens by itself when the agent changes files; while it's closed the header says
  "3 files changed ⇤".
- **Git steps back.** No "Git · main" row in the sidebar any more; Git, Tasks and Files are icons
  at the top right; the Git tab hides its branches / stashes / tags column until you press
  **Branches**.

### Added
- **Project groups.** Sort the sidebar's projects into groups (Foxa, Personal, Clients …): the
  Projects **+** menu → New project group…, a project's right-click → Move to group, or drag it
  onto a group. Groups fold, have a colour and keep ⌘1…9 in their order.
- **Pinned and unread chats.** Pin a chat to the top of its project (right-click → Pin to the
  top). A chat that answered while you were elsewhere shows a dot. Long lists show the first few
  and "Show n more".
- **Sync.** One click pulls what's new and pushes yours — in the status bar, and as the main
  button of Changes / History when both sides moved on. A conflict stops it before the push, and
  the conflict banner can hand the conflicts to an agent (✨ Let an agent resolve them).
- **Commit all.** With nothing staged, the commit box's button commits every change (still
  checked for secrets and big files first).
- **⌘⇧N** = New chat in… (pick the project); typing a sentence in ⌘K offers "Ask in <project>:
  …"; the status bar's "n ready ›" goes through the chats waiting for your review one by one.
- **Compact** density (Settings → General): everything a little smaller and denser.
- **You can see git work.** While FoxLayers pushes, pulls, syncs, commits or fetches, the button
  you pressed says so ("Pushing…", "Committing…") with a spinner and can't be pressed twice, a
  light runs along under the tab strip, and the status bar shows what runs, for how long and what
  waits ("Syncing… 7s · 1 waiting") — then "✓ Push done" (or "✕ Push failed") for a moment.

## [0.7.10] - 2026-12-21

### Changed
- **Text like Orca.** On macOS the app now uses the system font, SF Pro (at its text size cut),
  in place of Inter — narrower, lighter and easier to read, like Orca and native Mac apps; Thai
  stays in the looped Noto Sans Thai Looped. In answers, headings are barely bigger than the
  text (no lines under them), bold is semibold, lines are a touch closer (1.5), links are blue,
  and your messages sit in a neutral grey bubble instead of a blue one.

### Fixed
- **Pull is there when your branch and its remote have both moved on.** Changes / History only
  offered Push 2 when a branch was 2 ahead and 2 behind (a push the remote turns down); now
  **Pull 2** is the main button, with Push 2 beside it. The page's title and lead wrap before its
  buttons instead of running under them on narrow windows.
- **Clone from Projects → Remote shows what it's doing.** After Clone, the repository's row says
  Waiting… / Cloning… with a spinner instead of looking untouched (the only sign was a small line
  in the status bar), and a clone that fails keeps git's reason on the row in red with **Retry**.
  Failed git jobs now say why in their notification — the `fatal:` / `error:` line — instead of
  their first line ("Cloning into 'x'…", which read like it was still working).

## [0.7.9] - 2026-12-15

### Changed
- **Nothing pops up over the chat on hover any more.** Copy / Quote… over an answer and ↶ Restore
  files to here beside your messages appeared as the mouse passed and moved the text. Select text
  and press ⌘C / ⌘L; the chat's ⋯ menu has Copy the latest answer and Quote from the latest
  answer…; the turn card's checkpoint ↶ and the Info tab restore files.

## [0.7.8] - 2026-12-15

### Changed
- **Thai is easier to read.** Thai text now uses Noto Sans Thai Looped — the looped letters most
  Thai is set in (like macOS's Thonburi, which Orca shows) — instead of the loopless Noto Sans
  Thai, which looked like Latin at chat sizes. Answers get a little more room between lines.
- **Nothing pops up under an answer any more.** "Run the n steps as parallel agents" no longer
  appears under the latest answer (it moved the text as it came and went); it's in the chat's ⋯
  menu. Plan mode's Approve plan & go stays.
- **Delete chat** in a chat's right-click menu (in place of Discard chat…): a chat with nothing to
  lose — merged, or no commits and nothing uncommitted — goes at once; one with work that isn't
  merged still asks first. ⌘K still finds the conversation.
- **The Dashboard's cards lead with what you said last** — what the chat is on now — instead of
  its first message; the chat's title is in the card's hover.

### Fixed
- Code inside bold text (``**use PIN `123456`**``) showed its backticks; links in bold text
  weren't links.
- The items of a numbered list didn't line up ("1." is narrower than "2.").

## [0.7.7] - 2026-12-15

### Changed
- **Keep talking while background tasks run.** When an agent has started something in the
  background (a dev server, a watcher, a long test run) and answered, a message you type now
  goes straight in as a new turn — the background tasks carry on — instead of waiting until
  they all end. The chat's message says "sent while its background tasks run".

### Fixed
- **FoxLayers couldn't be opened again after closing its window.** After a click on the
  floating status, opening FoxLayers from Finder, Spotlight, Launchpad or the Dock did nothing.
  It now answers macOS's "open again" request directly, whatever was clicked before.

## [0.7.6] - 2026-12-15

### Changed
- **The floating status stays on screen (macOS).** It no longer hides when FoxLayers comes in
  front: it's there all the time — over FoxLayers, over other apps, and with FoxLayers closed
  into the menu bar (it used to vanish with the window).

### Fixed
- **A crash while FoxLayers was closed into the menu bar.** A speech bubble, the floating panel
  or its chat window opening while the main window was hidden or minimized could crash
  FoxLayers ("the user callback was never called").
- **The floating status flickered.** Every time FoxLayers came in front or went behind, its
  window was closed and made again, and macOS faded the old one out beside the new one — it
  looked like it blinked and doubled.
- **Closing the window could bring it straight back.** Closing FoxLayers into the menu bar
  sometimes opened the window again at once.
- **Two screens.** The floating status can now live on any screen, also one to the left of or
  above the main one (it used to snap back), starts on the main screen whichever screen
  FoxLayers' window is on (it could start off-screen), and dragging it is no longer fought.
- While FoxLayers was hidden, bubbles didn't go away, a click elsewhere didn't close the panel
  or chat window, and the menu bar wolf stopped moving.

## [0.7.5] - 2026-12-15

### Changed
- **A new floating status (macOS).** The wolf is gone: in its place a small capsule with the
  FoxLayers Layers icon and what's going on in words — "1 needs you · 2 working · 1 ready". The
  ring of light round the icon still runs while agents work and glows yellow when a chat needs
  you. It grows away from the screen edge it sits at, and the panel and bubbles open above it.
- **Clicks only.** Hovering the capsule no longer opens anything: click it to open the panel,
  click again (or press Esc, or click anywhere else) to close it.
- **The chat window closes like a popup.** Esc, ⌘W or a click anywhere outside it closes the
  chat window opened from the capsule — what you typed stays in the chat.
- **⌘Q keeps FoxLayers running.** With "Keep running in the menu bar" on, ⌘Q now hides FoxLayers
  into the menu bar like closing the window does, so agents keep working. Quit from the menu
  bar wolf's menu to really quit.

### Fixed
- Clicking the floating status, its panel or its chat window could bring FoxLayers' main window
  back out of the menu bar, and the panel could open and close by itself as the mouse passed.

## [0.7.4] - 2026-12-15

### New
- **The floating wolf (macOS).** While you're in another app, FoxLayers sits at the bottom right
  of your screen: the wolf on a green disc in a ring of light — light runs round it while an
  agent works, it glows yellow when a chat needs you, steady green when work is ready, with a
  count on it. Drag it anywhere (it remembers where); it shows on every Space and over full-screen
  apps, and stays out of screen sharing.
- **Hover or click it** for every project and its chats, each with a status dot: what it's doing,
  or how long it has waited on you ("needs you · 3m 12s"). **Allow** what a chat asks right there,
  **Stop** one that works, or type in **Ask something new…** to start a chat. Your plan's use is
  at the bottom, with **Quiet 1 h** (no bubbles, notifications or sounds for an hour) and Hide
  the wolf.
- **A chat in its own window.** Click a chat in the wolf's panel and it opens in a window of its
  own — answer it and carry on without opening FoxLayers. Open in FoxLayers goes to its page.
- **Speech bubbles instead of notifications.** While the wolf is out, "Agent finished" / "needs
  you" show as a bubble beside it; a click opens the chat.
- **How long ago, to the second.** The Dashboard's cards say how long a chat has waited on you or
  been done ("13m 16s ago", yellow when it needs you), so a chat you forgot to answer stands out.

### Changed
- **Answers read more comfortably.** An agent's text is a size smaller (14 pt), tables too, and
  `code` in a sentence sits in a small box of its own instead of a band as tall as the line.
- The menu bar's quick panel has rounded corners.

### Fixed
- A picture pasted into a message sent while Claude Code was working never reached it (only
  messages that start a turn copied their pictures into the chat's folder).

## [0.7.3] - 2026-12-14

### New
- **See what an agent runs in the background.** When Claude Code starts something in the
  background — a command (`run_in_background`), a Monitor, a background agent — a bar over the
  message box says so: "2 background tasks running · 1 finished", and **Details ▾** lists each
  one with its kind (Shell / Monitor / Agent), what it is, how long it's been going and how it
  ended. When one ends, the chat says so where it happened ("✔ Background command … completed
  (exit code 0)"), and the agent carries on with its result.
- **"Waiting on background tasks" instead of a chat that looks stuck.** After its answer, Claude
  Code keeps its run open while those tasks work; the live line now says "waiting on 2
  background tasks · Watch the CI run" instead of looking like it's still writing.
- **On the Dashboard too.** The lead says how many background tasks are running, the Working tile
  adds "+ 2 background tasks", and a chat's card has an "2 in background" pill with what it's
  waiting on.

## [0.7.2] - 2026-12-14

### New
- **Select and copy an agent's answer.** Drag across an answer — paragraphs, list items and
  table cells together — double-click a word or triple-click a line, and ⌘C copies it. **⌘L**
  puts what you selected into your message as a quote, to ask about it. Esc with text selected
  only clears the selection (it no longer stops the agent).
- **Open a chat right on the Dashboard.** Click a chat on the Dashboard and it opens in a window
  over the map: read it, answer it, Stop / Review / Answer — the map stays behind. Esc or a click
  beside it closes it, and what you typed stays. **Open full page** (or ⌘-click a chat) goes to
  its page, and so does anything that needs its Changes, Files, Preview or terminal.
- **Notifications in FoxLayers' name.** On macOS, notifications now come from FoxLayers itself
  — they used to go out as Script Editor's, which macOS usually kept quiet. macOS asks once
  whether FoxLayers may send them, and a click on one opens the chat it's about. Settings →
  Notifications has a new **System notifications** section: on / off, also while FoxLayers is
  in front, whether macOS allows them (with the way to System Settings when it doesn't) and
  **Send a test notification**. The 🔔 in the sidebar links there.

### Changed
- **Answers are easier to read.** An agent's text wraps at a comfortable width (code, tables and
  diagrams still take the whole column), `code` in a sentence is a little smaller so it doesn't
  shout over the words around it, and list numbers sit on their item's line.

## [0.7.1] - 2026-12-14

### New
- **Dashboard.** The first entry in the sidebar: every chat of every project at a glance, live
  — working, needs you, ready for review and today's spend, then a map from FoxLayers to each
  project to its chats: light runs along the line of every agent at work (faster when it just
  did something), a chat that waits on you breathes in yellow, a ready one is green. Under it,
  each project's chats as a bar and the agents at work. Click a chat to open it.
- **Each project's tasks in the sidebar.** The project you're on has a **Tasks** row under Git
  with how many tasks are open in its ClickUp Lists (and how many are new) — one click to its
  tasks.
- **Clear merged chats.** The board's Done column has **Clear**, a merged card's ⋯ has **Remove
  from the list**, and the sidebar's "2 merged chats" row shows Clear on hover. Their work is
  merged already, so nothing is asked; ⌘K still finds them. A chat with changes that aren't
  merged stays.
- **Chats start from the latest base.** Before a chat makes its copy, FoxLayers pulls the branch
  it starts from (`develop` …) — moving it on without checking it out, or pulling it where it's
  checked out and clean — so a chat and the pull request it opens never start on a stale branch.
  The chat says what it did ("Pulled develop first — 3 newer commits"); offline or with local
  commits not pushed, it starts from your branch as it is.

## [0.7.0] - 2026-12-14

### New
- **Answer Claude Code right in the chat.** When it wants to run a command or edit a file that
  needs your OK, a card shows what it wants — **Allow**, **Always allow** `Bash(npm install:*)`
  (for the rest of the chat) or **Deny…** with a note about what to do instead (keys 1 · 2 · 3).
  When it asks you a question, the options are buttons, with Other… to type your own. The chat
  waits on you meanwhile: it's in *Needs you*, with the sound and the menu bar wolf. (It used to
  get a "needs approval" error and carry on without.)
- **Talk to it while it works.** A message sent while Claude Code is working goes straight in —
  it reads it at its next step, in the same turn — instead of waiting in a queue. **Stop** (Esc)
  now ends the turn cleanly instead of killing the agent.
- **See how full its context is.** A ring next to the model under the message box shows how much
  of the model's context window the conversation takes (yellow from 60 %, red from 85 %); a
  click has **Compact now** (`/compact`) and **What fills it** (`/context`). The model menu has
  **Effort** — low … max for Claude Code, low / medium / high for Codex.
- **Carries on after a usage limit.** A chat that stops because the plan's limit was hit waits
  with a card — "carries on by itself at 16:45" — and sends again when it lifts (the message it
  was on, or "carry on" if it had started); Carry on now / Don't.
- **Side questions (`/btw`).** `/btw why a token bucket?` asks the agent without it going into
  the conversation: the answer shows in a Side chat panel over the message box, with its own box
  for follow-ups and Add to message. Claude Code answers from a fork of the chat, so it knows
  everything the chat knows; nothing it does there changes files.
- **Add to chat (⌘L).** Lines picked in the Changes tab go into your message with ⌘L (or Add to
  chat); **Quote…** on an answer and *Add terminal text to chat…* in the terminal's ⋯ open the
  text to select the part you mean.
- **A suggested next message.** After a turn, the empty message box suggests what you'd likely
  say next ("Yes, go ahead", or a better guess from Claude Haiku — a tiny call); **Tab** takes it.
  Off in ⚙ Options.
- **Mark up a picture before you send it.** A pasted, dropped or 📷 screenshot in the chat's
  message box has a **✏** on its chip (or click its picture): the picture opens big with a Pen,
  a Box, an Arrow and numbered **Pins**, five colours, three widths, Undo / Redo (⌘Z / ⇧⌘Z) and
  Clear. Each pin gets a note in the list beside the picture. **Done** puts a copy with your
  marks in the chip's place — the original stays as it is — and adds the notes to your message
  ("Notes on screenshot.png: 1. make this button bigger …"), so the agent reads both. Pictures
  in the conversation have **Mark up & attach** too, in the big picture viewer.
- **Find in a chat.** ⌘F (Ctrl+F) opens a find bar over the conversation: type, see "3 of 12",
  go through the matches with ↑ ↓ or Enter / ⇧Enter, Esc to close. It looks through everything
  in the chat — your messages, the agent's answers, its tool calls and notes. Rows with a match
  are marked, the current one scrolls into view and opens when it was folded (tool calls, a long
  message). Esc closes the bar before it would stop a working agent.
- **Search every chat.** Type in the jump bar (⌘K, or Search in the sidebar) and the **Chats**
  group lists the messages that match, in every project's chats — merged ones too, and chats you
  discarded. Pick one to open the chat with its find bar on that word. Discarded chats are now
  kept in a history (the last 500): their hits open a read-only transcript with **Restore** (the
  conversation in a new chat's message box) and **Delete from history**.
- **Diagrams and charts in answers.** When an agent answers with a ```` ```mermaid ```` block,
  FoxLayers draws it, right in the chat — no browser, nothing sent anywhere: flowcharts (every
  direction, the usual node shapes, labelled and dotted / thick links, subgraphs as boxes),
  sequence diagrams (participants and actors, notes, `loop` / `alt` / `opt` boxes, numbered
  messages), pie charts and bar / line charts (`xychart-beta`). Wide diagrams scroll sideways;
  **Source** shows the text and **Copy** copies it. Other diagram types show as text with a
  note. PR and issue text draws them too.
- **▶ Run on shell blocks.** A `bash`, `sh`, `zsh`, `shell` or `console` block in an agent's
  answer has **▶ Run** at its top right: it runs in the chat's folder (prompts and output
  lines of a `console` block are left out), and its output shows under the block with the exit
  status and how long it took. **■ Stop** ends it and anything it started; it stops by itself
  after 10 minutes. **Send to chat** puts the command and its output in the message box.

## [0.6.6] - 2026-12-14

### New
- **Pictures in the agent's answers.** When an answer names an image, a page, an SVG or a PDF
  (`mockups/desktop.png`, a Markdown image or link, a bare path), it shows under the answer as a
  picture with its name. Click a picture to see it big — ‹ › or the arrow keys go between them,
  with Show in Files, Open and Reveal. Pictures the agent made with a command (a screenshot)
  show too, not only files it edited.
- **Live preview of the chat's own pages.** Click a page (`index.html`) in the chat, use **Live
  preview** in the Files tab, or type a file path in the Preview tab's address bar: the page
  opens in the Preview tab with its CSS, scripts and pictures, and reloads by itself whenever
  the page or a file it uses changes (● Live). The Preview tab lists the chat's pages when it
  has no page yet. Open in browser serves the page the same way, so it reloads there too.
- **New chats work on the current branch by default.** The New chat page and Home have a
  **Current branch · main** tick, on by default: the agent works right in the project's folder,
  on its branch. Untick it to give the chat its own copy on a new branch (from the branch you
  pick). It warns when another chat is already working in that folder.
- **Long briefs.** The message box grows with what you type, up to a third of the chat, then
  scrolls; **⤢** makes it most of the chat's height. Long messages show how many lines and
  characters they are, and once sent they're folded to their first lines (Show all ▾).

### Fixed
- Quitting FoxLayers after the Preview tab had shown a page no longer crashes on the way out.

## [0.6.5] - 2026-12-11

### Fixed
- **An agent that isn't signed in no longer looks like it answered.** "Not logged in · Please
  run /login" used to show as Claude Code's reply, and typing `/login` only got "isn't available
  in this environment". Now the chat shows a card — what it said, which settings FoxLayers runs
  it with — and the header says *Not signed in* with **Sign in…**. Sign in opens the agent's own
  sign-in in a window (Claude Code: `claude auth login`, Codex: `codex login`); once you're in,
  your message goes again by itself, the steps carry on, and anything you queued follows it.
  Chats that already failed this way show the card when FoxLayers opens.
- **Use a sign-in that's already on this computer.** When Claude Code is signed in somewhere else
  here — another profile, or Orca's Claude Code profiles — one click runs the chat with those
  settings, and new chats use them too (it becomes the default profile).
- Codex without a sign-in stops at once (it used to retry for 10+ seconds with a red error line
  for every try); its other reconnects are faint notes, not errors.

### New
- **`/login` works in a chat**, and so do Claude Code's commands that only its own interface has
  (`/status`, `/memory`, `/permissions`, `/hooks` …): FoxLayers opens that interface in the
  terminal, on the chat's conversation, with the command. `/` lists them with the snippets.
- **Know before you start.** New chat, Home (under the message box, and the AI agents list) and
  Settings → Agents → Sign-in say when an agent isn't signed in, with Sign in right there.
- **A default profile per agent** (Settings → Agents → Profiles → Default): new chats use it when
  none is picked.

## [0.6.4] - 2026-12-11

### Fixed
- **A ClickUp task's window opened as a thin strip** (one line with a scroll bar) when the task
  was still loading as it opened; it now grows to fit the task, up to the height of the window.

## [0.6.3] - 2026-12-11

### Changed
- Settings has a gear icon (sidebar and the menu bar panel) instead of sliders.

## [0.6.2] - 2026-12-10

### Changed
- **Git, Tasks and Files are always at hand.** They sit at the right of the tab strip (Git with
  the number of changed files), so they're one click away even after their tab was closed. The
  project's own row in the sidebar now says "Git · <branch>".

### New
- **Right-click a chat in the sidebar:** Open, Rename…, Hide from the sidebar (it stays on the
  board and in Inbox, and shows again when you open it) and Discard chat… (asks first).

## [0.6.1] - 2026-12-10

### New
- **PR & CI in the chat.** A new inspector tab shows the chat's branch on GitHub: whether it's
  pushed, its pull request (or Push & open a pull request), and every check CI ran on it — with
  ✨ Fix the failing checks, which puts the failing runs in the message box for the agent.
- **Pictures from Preview (macOS).** Pick now attaches a picture of the element you clicked (with
  a little room around it) next to its selector and text, and the 📷 button attaches a picture of
  the whole page — the agent sees what you see.
- **Preview reloads itself** when an agent's turn changed files ("Reloaded — the agent changed 2
  files" over the page for a moment).
- **Tasks in a chat read as cards.** A ClickUp task handed to a chat shows as a card — its key
  (opens it in ClickUp), name, status and list — instead of the whole prompt; The whole task ▾
  unfolds it.
- **✨ Ask about it** on a commit in History opens New chat with a question about that commit
  ready to send.

### Changed
- The chat's inspector is a little wider by default (Preview needs the room); its tabs are
  Changes · Files · Preview · PR & CI · Steps · Info (⌘⌥1–6).

## [0.6.0] - 2026-12-10

A new FoxLayers: you open it into your work — a project and its chats — and everything else
(Git, GitHub, tasks, a browser for your app) is a helper around the chat.

### Changed
- **FoxLayers opens on your work, not a dashboard.** The window is now a sidebar, tabs and a
  status bar, the way agent chats want it. The sidebar lists every open project with its chats
  under it — what needs you first, then what's working, what's ready — plus Search, Inbox (every
  project's chats on one board), Tasks and Automations at the top; drag a project to reorder.
  FoxLayers starts on the project and the chat you had open. A project's chats, Git, Files and
  Tasks open as tabs over the page (closing one shows its neighbour). The status bar shows the
  branch (click to switch), what's to pull / push, uncommitted changes, running scripts, CI and
  your AI usage. The project rail, the five-group menu and the title bar are gone.
- **The chat page is calmer.** The header is one line — the title, its status and the main
  button —; the branch, model, ClickUp tasks and cost sit in a quiet line under the message box.
  When a turn leaves work behind, its card has Review changes and Merge or open a PR right there.
- **Git and GitHub share one tab.** A row along its top: Changes · History · Pull requests ·
  Issues · Actions · CI · Releases. Branches, stashes, tags and remotes sit in Changes / History's
  own column.
- **The theme follows your system** (dark / light) — Settings → General → Theme picks System,
  Dark or Light, and the moon / sun at the bottom of the sidebar switches it.

### New
- **A browser in the chat: Preview (macOS).** The inspector's new Preview tab shows the chat's
  dev server — the address its run printed appears by itself — or any address you type, right
  next to the conversation. Back, forward, reload, Desktop / Tablet / Phone widths. **Pick**
  an element of the page and its selector, text and size go into the message box ("this button
  is too close to the edge"). The page's console errors and warnings are counted under it —
  **Send to chat** hands them to the agent. While a chat's run serves a page, a pill over the
  message box takes you there. On Windows / Linux the tab offers Open in browser.
- **Hand tasks to a chat that's already working.** Type **#** in a chat's message box to pick a
  task: a ClickUp task joins the chat (status, ticks and the comment go back to ClickUp as when a
  chat starts on it) and is sent as its next step; a GitHub issue or pull request assigned to you
  goes in as text. On the Tasks page, ticked ClickUp tasks have **Add to “…”** — the chat you were
  just in — next to Start.
- **New chat is a page.** New chat (⌘N, the sidebar, `+` on the tabs) opens a page with a big
  message box — agent, model, base branch, its own copy or right here, Plan first — and starting
  points from what's going on in the project: CI failing on the branch (Fix it), a merge conflict
  or uncommitted work in its folder (right here), review requests (Review it). More options… opens
  the full dialog. The chat it starts takes the page's tab.

## [0.5.0] - 2026-12-10

### New
- **A sound when an agent finishes, needs you, or new work comes in.** Settings → Notifications
  (a new page) picks a sound for each: an agent finished, an agent needs you (it asks, wants a
  permission or stopped with an error), new work came in (a new, reopened or newly-yours task in
  a watched ClickUp List, or a review request on GitHub) and — off unless you turn it on — CI
  finished. Choose among the system's sounds (on macOS its alert sounds and the ones in
  ~/Library/Sounds) or a file of your own; picking one plays it, ▶ plays it again. Set the
  volume, and whether it rings while FoxLayers is in front too or only from the background /
  the menu bar. A chat with Steps or Auto-test rings once, when it's really done, and several
  things at once ring once — the most urgent.
- **Updates no longer get in your way.** A new version shows in a small card at the top right
  instead of a window over everything: keep working while it downloads in the background, fold
  open What's new, and choose Restart now — or Later, and it installs when you quit. FoxLayers
  now looks for updates every hour while it runs (in the menu bar too), and each time it opens.
- **A quick panel from the menu bar wolf (macOS).** Click the wolf and a panel opens under it:
  what your agents are doing (needs you · working · ready for review), each chat with its button
  — Answer, Open, Review —, your plan's usage as bars, and New chat / Open / Settings / Quit. It
  closes when you click elsewhere or press Esc. Right-click the wolf for the menu as before.
- **Agent chats are easier to read.** The conversation and the message box sit in a centred
  column (at most ~860 pt) however wide the window is; answers are larger (15 pt) with more line
  height and more room between paragraphs, headings and lists — Thai reads more comfortably too.
- **Chat right on the branch you're on.** New chat has **Right here — in the project's folder,
  on its current branch**, and Home's branch picker starts with **Right here — on <branch>**: no
  copy and no new branch, the agent edits your folder like running it in a terminal (commit from
  Git → Changes). Merge, Update from base and Restore don't apply to such a chat, Discard only
  removes it from the list, and FoxLayers refuses to delete, reset or merge a project's own folder
  as if it were an agent's copy, whatever asks.
- **See what the agent made, in the chat.** When an agent creates or changes an image or an
  HTML page, a picture of it shows under that step (a click opens it in the Files tab). HTML pages,
  SVGs and PDFs open **Rendered** in the Files tab (macOS Quick Look draws them as they look), with
  a switch to the Source and **Open in browser** for pages.
- **Settings in clear categories.** General · Notifications · Agents · Git & commits · Diff · Safety ·
  Integrations · Command line · Updates down the left, the chosen one on the right with a line of
  what it's about, and a search box ("clickup", "signing", "theme" …) that goes straight to it.

### Fixed
- **New pull request: the branch lists' filter works.** Clicking "Filter branches" in the base /
  compare list closed the list, so it couldn't be typed in. Now the filter takes your typing as
  soon as a list opens, Enter picks the first branch shown, and Esc closes only the list, not the
  form.

## [0.4.1] - 2026-12-10

(0.4.0 was tagged but never released — everything below is new since 0.3.1.)

### New
- **ClickUp: pick a folder, watch the List you're looking at.** The ClickUp page's filters now go
  Space › **Folder** › List — a folder narrows the List picker (and the tasks) to its Lists, shown
  by their own names. Right after the filters, **Watch this List** (or "Watch this folder's n
  Lists") watches what's picked; watched Lists say so in the List picker.
- **The update button says which version.** The title bar's update pill shows the new version
  in a chip of its own — "Update v0.4.1", "Downloading 42% v0.4.1" (with a fill that grows),
  "Restart to update v0.4.1" — and its hover says which version you have now.
- **ClickUp: a task opens in a window over the list.** Clicking a task (on the ClickUp page, a
  project's Tasks or Home) shows its details in a window on top — the list, its filters and
  your ticks stay right where they were; Esc, a click beside it or × closes it, and a subtask
  opens in the same window. Two Lists with the same name in "Link … here" now say which folder
  each is in.
- **ClickUp: choose where the work goes, and what happens when it's done.** The start bar's
  "When it starts" can now say **Work right on [branch]**: the agent still works in its own
  copy, but when it's done its commits go straight onto that branch (a fast-forward when
  nothing else moved it) — no `cu/…` branch left to merge. A new **Then:** row picks what
  comes next: leave it for review, **Merge into [branch]** (optionally pushed — it catches up
  with the remote first), or open a pull request as before. The merge happens where that
  branch is checked out, else in a throw-away copy; a conflict is undone and the chat says so.
  Remembered per project.
- **A clearer project menu.** The open group is a card, so where it starts and ends is plain to
  see; every group has a ▾ / ▸ to fold or unfold it right there (several can be open at once,
  remembered), and Git's Branches / Stashes / Tags / Remotes are now its own small headings,
  indented under it, instead of looking like groups of their own.
- **The project rail shows agents at work.** A project whose agent is working gets a spinner on
  its square (the project you're in too), and with names shown its second line says what's
  going on — "Claude working · 0:43", "Claude step 2/3", "2 chats working".
- **ClickUp Watch per project.** On a project's Tasks page, 🔔 Watch is about that project's
  Lists only (with "Watch all of them"); on Home the Lists are grouped by project. Notifications
  name the project: "ClickUp · askmepagev2 — 2 new tasks in Sprint 12".
- **Code → Files is an editor.** Text files open in place with line numbers and syntax colours;
  ⌘S saves, Revert drops the edits, a ● says what's unsaved. Markdown has Preview | Edit. Picking
  another file over unsaved edits asks Save / Discard first, and a file changed on disk (by an
  agent, a checkout) is re-read — or, when you have edits, you choose. In a chat's Files tab it's
  read-only while the agent works.
- **FoxLayers keeps running in the menu bar (macOS).** Closing the window no longer stops your
  agents: FoxLayers stays in the menu bar, where a wolf shows how things are — asleep when
  nothing's going on, running while an agent works, howling when one needs you, wagging its tail
  when work is ready for review. Its menu lists the chats (click one to open it), brings the
  window back and quits; opening FoxLayers again brings the window back too. Turn it off in
  Settings → Menu bar (then closing the window quits, as before).

### Fixed
- The Windows build's lint check passes again (test helpers that only run on Unix, a large enum).
- **Thai text: the cursor lands on the right letter.** After an "ำ" (ทำ, น้ำ, จำ …) the text
  cursor, selections and clicks in every text box were one letter off for each "ำ" before them —
  the cursor at the end of a message was drawn on top of the letter before the last one. egui's
  text layer (patched in `vendor/epaint`) now keeps the extra glyph of "ำ" with its letter.
- **Answers render properly in agent chats** (and PR / issue text): tables share the width by
  their content — no more columns squeezed to a few letters a line — with a header row and rules
  between rows; a list item's next lines stay in the item instead of falling out as a paragraph;
  **bold** is really bold.

## [0.3.1] - 2026-12-09

### Fixed
- Read staged LFS pointers from their Git object size, rather than the original worktree file size, and refresh the index after external Git operations.
- Accept Git bisect output from current Git versions while verifying the exact first bad commit.

### Distribution
- Download FoxLayers for macOS, Windows and Linux at https://foxtrova.com.
- Windows Setup is included alongside the portable ZIP.
- Website update feeds are signed and served from https://foxtrova.com/updates/foxlayers/.

### New
- **Updates from the website, the way FOXTRACE updates.** FoxLayers reads a Sparkle appcast
  from its website (`/updates/macos-arm64.xml`, `windows-x64.xml`, `linux-x64.xml` …) — the
  same format FOXTRACE uses, so one website and one set of tools serve both — and installs a
  download only when the feed and the file carry a valid Ed25519 signature and the right size.
  A new version brings up an update window like Sparkle's: what's new, then **Install Update**,
  **Skip This Version** or **Remind Me Later**, a progress bar while it downloads and **Install
  and Relaunch** once it's checked (with "Automatically download updates" it downloads first and
  asks when it's ready). Releasing: `foxlayers appcast keygen` makes the key, `foxlayers appcast
  build` writes the signed feeds and a `latest.json` for the website's download page, and the
  release workflow does it automatically once the key is set (docs/RELEASING.md). Until the
  website is live, updates keep coming from GitHub Releases.
- **ClickUp: watch Lists and hear about new work right away.** 🔔 **Watch** on the ClickUp page
  (or Settings → ClickUp) picks the Lists to keep an eye on — optionally only tasks assigned to
  you. Every two minutes while FoxLayers is open it asks ClickUp what changed and tells you
  about **new tasks**, **reopened** ones (back from done / closed, or into a "Re-open" status)
  and tasks **newly assigned to you**: a system notification, a line under the 🔔, an **orange
  dot** on the project's square in the rail (and on ⌂ Home), an orange count on Home → ClickUp
  and on the project's Tasks, and an orange **New / Reopened / Assigned to you** chip on the
  task's row until you open or tick it ("n to look at" marks them all seen). The first look at a
  List only learns its tasks, so watching one doesn't flood you.
- **ClickUp: tasks an agent already has say so.** A task in an agent chat shows where it is on
  its row — **● Agent working** (turning), **Queued · 2 of 3** (one by one), **Needs you**,
  **Ready for review** — instead of its checkbox, so it can't be ticked and started twice; click
  the chip to open the chat. Its task page says which chat has it, with **Open the chat**, and
  Ask an agent / Tick are off until the chat is merged or discarded.
- **FoxGit is now FoxLayers.** A new name and a new icon — the fox resting on stacked layers,
  on the deep green of the new look. The app is `FoxLayers.app` (Windows: FoxLayers, Linux:
  `foxlayers`), the command-line tool is `foxlayers` (Settings → Command-line tool links `foxgit`
  too, so scripts keep working), and every screen says FoxLayers. Nothing moves: your projects,
  agent chats and their copies, settings, usage history and signed-in accounts carry on as they
  were (the data folder and keychain entries keep their old names on purpose), and `.foxgit.yml`
  team files and `FOXGIT_*` variables work as before.
- **A new look (the FoxTrace look).** FoxGit is light by default now — white pages, a pale
  green-grey sidebar, deep green accents, cards with thin borders, coloured status chips — with
  the same navigation as before. The fonts are Inter, Noto Sans Thai (Thai text looks much
  better) and JetBrains Mono, bundled with the app, with real bold weights; icons are one set of
  line icons everywhere. The rail and the project menu run the full height (the FoxGit logo /
  menu sits on top of the rail); the bar over the page has the path, the ⌘K search, "● n
  working" and the usage chip. The menu starts with a project card (folder, branch, ↓ / ↑ with
  counts) and ends with how the branch stands against its upstream ("Up to date with
  origin/main · fetched 2 min ago"). Every page starts with the same header — what it is, what's
  pending ("3 files changed · nothing staged · 2 commits to push") and its actions on the right
  (Push 2, Stash, Branch, Fetch; New pull request; Open in editor; New chat …); Changes shows its
  file lists, diff and commit box as cards. The dark theme is still there (☰ menu → theme) with
  the same green accent; existing installs switch to the light look once.
- **A simpler project menu.** Only the group of the page you're on is open — the others (AI ·
  Git · GitHub · Code · Tasks) are one clear line each with their summary (● 1 working · ! 1,
  ± 3, PR 5 · CI ●, dev, CU 12); a click opens the group where you left it. Group names are
  bigger and easy to find, the open group's items are plain text lined up under its name on a
  guide line (the selected one lights its part of the line; chat status dots sit on it), and
  Pull / Push are ↓ / ↑ buttons with the number of commits. The Tasks group lists only the
  sources the project can use (GitHub with a GitHub remote, Linear once it's connected).
- **ClickUp remembers each project's own choices.** Every project's Tasks page keeps its own
  filters (Assigned to me / Everyone, Space, List, status), its own ticked tasks and the task
  that's open — switching projects no longer carries one project's filters to the next; a
  project you open for the first time starts in the Space its Lists are linked to. The start bar
  remembers, per project, the **agent and model**, **Move to**, **Tick finished checklist
  items** and **Comment** (next to the start-from branch and pull request it already kept);
  Settings → Integrations → ClickUp holds the defaults for projects that haven't picked their
  own. Ask an agent on a task page uses its project's choices too.
- **ClickUp: choose what happens when the work is done.** The start bar now has two rows.
  **When it starts:** *start from [develop ▾]* (the chat's copy starts from `develop` when the
  project has it — local or `origin/develop` —, else the default branch, else the current one)
  and *Move to [dev in progress ▾]*. **When it's done:** *Tick finished checklist items*,
  *Move to [ready to test ▾]* (the List's statuses; remembered per List; first guess = the first
  status named "ready" / "test" / "review"; never backwards), *Comment*, and *Open a pull request
  into [develop ▾]* with **Draft** (off = ready for testers). One by one opens one pull request
  after the last step went well, side by side one per chat; its title is the task's name (or
  "ClickUp: 5 tasks (#z9ba4yucqt …)") and its body lists every task with its link plus the
  agent's summary. With a pull request, the tasks move to the done status and get the PR link
  only once it's open; without one, right after their turn (and its tests). A failed or
  stopped turn never moves a task to the done status. Every choice is remembered (branches and
  PR per project, the done status per List).
- **ClickUp tasks as a ClickUp-style List view.** Tasks are grouped by status in the List's own
  order (open → in progress → done → closed) under a **coloured status pill** with its count, a
  tick-all box and ▾ / ▸ to fold (done / closed groups start folded); **Group by** Status ·
  Priority · List · Assignee · None (remembered). Aligned columns **Name · Assignee · Due date ·
  Priority · List** (List only when the tasks are in several Lists; on a narrow window List goes
  first, then priority labels, then names next to the avatars). Each row has a status ring, the
  task key, the name with its **tags** as coloured chips and **↳ n** subtasks (subtasks sit
  indented under their parent when both are in the group), **overlapping avatars** with
  ClickUp's initials and colours, a relative **due date** (red when overdue, amber today) and a
  **painted priority flag**. A "[Prefix]" every task of a group shares is shown once, in the
  group header. The task page matches: Space › Folder › List, status pill, assignees, due,
  priority, tags, checklists with progress (2/5), subtasks with their status pills (click one to
  open it), comments with avatars. Home's ClickUp panel uses the same compact rows.
- **Project rail**: hovering a project shows its full name, branch and shortcut right away; **»**
  (or right-click → Show project names) widens the rail to show every project's name and branch
  (« hides them, remembered). Projects whose initials would be the same get different ones
  ("askmepage" AE, "askmepagev2" A2).
- **The agent chat is a workbench.** A header with the task's title and pills — `⎇ branch`,
  `from <base>`, status with time (**● Working 2:13** / Needs you / Ready for review / Failed /
  Idle), model, ClickUp tasks, cost (hover: tokens) — and **one main button that follows the
  state**: **■ Stop Esc** while it works, **Review & merge ▾** when it's done with changes
  (Merge, Squash, Push & PR, Open as tab, Discard), **Answer** when it waits for you; ⋯ keeps
  everything else (rename, fork, review with…, retry with another agent, update from base, run
  tests, continue in the agent's terminal, open in editor / Terminal app, workspace setup,
  CLAUDE.md). In the conversation your messages are bubbles that say how they were sent
  ("step 2 of 4 · sent automatically", from ClickUp, auto-test, review comments), **every run
  of tool calls folds into one activity row** ("6 actions · Read … · Edited orders.rs +32 −4 ·
  Ran cargo test" — click a file chip to open it on the right), **a summary card closes every
  turn** (files, Auto-test's result, time, cost, **checkpoint ↶**), and a **live line** says
  what the agent is doing ("● editing tests/orders.rs · 0:42 · Esc to stop"). The composer is
  one card: the **Steps tray** on top (next steps, ⏸ Pause / ▶ Run, edit ▾), attached files and
  images as chips, `@` picks a file, **`/` picks a snippet**, then model, Chat | Plan, ⚙ (run
  commands, Auto-test, Auto PR, profile), 📎, 📷 and **Send ⌘↩** (Queue while it works).
- **The chat's inspector** on the right (⌘B hides it, ⌘⌥1–4 switch tabs, drag to resize;
  it hides itself on a narrow window): **Changes** (the diff since the base, now with syntax
  colours; the file being edited right now says ● editing; comments to the agent as before),
  **Files**, **Steps** (the full editor) and **Info** (branch, copy, agent / model / profile,
  tokens and cost, ClickUp tasks, every checkpoint with Restore); the chat's **terminals**
  under them (▶ Run app, localhost link, a shell, Continue in Claude Code, ⤢ in place of the
  chat); and "2 files · ahead 1" with **Push & PR** and **Merge into main ▾** at the bottom.
  Terminal-mode chats show their terminal as the main area (Chat | Terminal in the header).
- **A workspace layout — work with AI first, git built in.** FoxGit opens on **Home**: a big box
  to start work (what to do, project, base branch, agent + model, Chat | Terminal, Plan first →
  **Start ⌘↩** opens a new workspace with the agent on it, or **Open empty chat**), idea chips,
  every agent at a glance in **Needs you · Working · Ready for review** (step n/m or time; View
  diff, Merge, PR right there), a **Tasks** panel (GitHub issues / PRs assigned to you, Linear
  issues — tick some, then **▶ One by one** = one chat with Steps or **⚡ Side by side** = a chat
  each; ClickUp with its own list and start bar), your projects (branch, changes, CI, agents,
  last commit), and on the right AI usage meters, next automation runs, recent CI and pull
  requests waiting for your review.
- **Project-first navigation in three levels.** Level 1 — the **project rail** at the left
  edge: ⌂ Home, then a rounded square per open project (its initials and colour, a white bar on
  the one you're in, a yellow badge = chats waiting for you, a green dot = a dev server runs;
  drag to reorder, right-click to close / reveal / open in the editor or Terminal app / copy the
  path), `+` to open or clone, and 🔔 notifications, ⚙ Settings and your account at the bottom.
  Level 2 — **the project's menu**: its name (▾ menu), a **branch chip** that switches branches
  (with a filter and New branch…), **↓ Pull** and **↑ Push**, then five groups that fold to one
  line with a summary (`● 1 · ! 1`, `± 3`, `PR 2 · CI ●`, `● dev`, `CU 6`), remembered per
  project:
  **✦ AI** (+ New chat ⌘N, the project's chats with their state — spinner, waiting for you,
  ready —, Board, Automations), **⎇ Git** (Changes, History, and when you're in Git the
  branches as folders, stashes, tags, remotes, worktrees, submodules, Git LFS with every menu and
  drag & drop they had), **◎ GitHub** (Pull requests, Issues, Actions with what's running,
  Releases, CI of the current branch), **⟨⟩ Code** (Files, Search, Run — the scripts, what runs
  and its `localhost` link —, Terminal) and **☑ Tasks** (ClickUp tasks of the Lists linked to
  the project, its GitHub issues, Linear — tick and hand them to an agent). With ⌂ Home picked,
  the menu has Overview, Needs you / Working / Ready for review across every project, every
  project's tasks, AI usage, Automations and a board of every project's chats.
  Level 3 — the page: a chat, Changes / History full width, GitHub, Files, Search, Tasks.
  A slim title bar keeps `project › group › item`, the jump bar (⌘K) and the usage chip. The
  menu folds to icons in narrow windows (or by hand). Shortcuts: ⌘1…9 projects, ⌘⇧H Home,
  ⌘⇧A AI, ⌘⇧G Git, ⌘⇧U GitHub, ⌘⇧F Search, ⌘⇧I Tasks, ⌘N new chat.
- **Code → Files**: the project's own files as a tree with a preview (Markdown, pictures, code
  with line numbers), Open in editor, Reveal, and "Mention" starts a chat about the file.
- **Changes / History** run full width and keep every git action in their own toolbar (Commit,
  Fetch, Branch, Stash, Git Flow, ☰ Repository, Refresh, Log).
- The **jump bar** also finds workspaces (every project's checkout and chats), GitHub tasks
  from the inbox and the current project's **files** (opened in quick edit).
- The project tab strip is still there: Settings → Appearance → **Show project tabs**; ⌘1…9 and
  Ctrl+Tab switch projects either way, and the breadcrumb's project menu lists them.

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
- **Syntax highlighting** in diffs (working copy, commits, stashes), file history, blame and the
  quick-edit window — TypeScript / TSX, Vue, Svelte, Rust, TOML, Python, Go, CSS, Dockerfile and
  ~200 more languages. Each side of a diff is coloured from the whole file, so a hunk inside a
  long comment or string is right; the word-diff highlights stay on top. Settings → Diff →
  Syntax highlighting turns it off.
- **Side-by-side diff**: the Unified | Split toggle in the diff header shows the old file on the
  left and the new one on the right, line by line, with one scroll. Staging works the same — hunk
  buttons, click or drag removed lines on the left and added lines on the right. Remembered for
  every diff (History, stashes, file history too).
- **Diff options** (⋯ in the diff header, and Settings → Diff): **ignore whitespace** (at end of
  line, changes in amount, or all), **show whitespace characters** (· spaces, → tabs, trailing
  whitespace and `CR` line endings marked) and **tab width** 2 / 4 / 8. While whitespace is
  ignored the diff isn't the real one, so hunk / line staging is off (stage the whole file).
- **Image diff**: changed pictures (png, jpg, gif, webp, bmp, ico) are shown as pictures instead
  of "Binary file" — **Side by side** (with their dimensions and the size change), **Swipe** and
  **Onion skin**. Works in Changes, History and stashes.
- **Markdown preview**: a **Diff | Preview** switch above the diff of a Markdown file renders the
  new version.
- **Line staging for new and deleted files**: untracked, newly added and deleted text files show
  their content as hunks too — stage, unstage or discard single lines or hunks of them like a
  modified file (byte-exact, the executable bit kept). Picked lines also survive a refresh that
  changes nothing (switching back to FoxGit, the file watcher).
- **Changes as a tree**: a **List | Tree** switch above the Staged list groups the staged and
  unstaged files by folder (single-child folders on one row, like `src/api/middleware/`), with
  file counts, expand / collapse, and stage / unstage / discard of a whole folder. Picking
  several files and ↑ / ↓ work in the tree too; the choice is remembered.
- **History filters**: **All branches / Current**, **First-parent**, and **Filters** for author,
  date (last 7 / 30 days, last year, or a range) and path (commits that changed a file or
  folder). The graph stays connected, like `git log --graph -- <path>`; pills under the search box
  say what's filtered, with **Clear filters**.
- **Branch visibility in the graph** (like GitKraken / Fork): hover a branch or tag in the
  sidebar for its 👁 eye to hide it from the graph; right-click → **Hide / Solo in graph** and
  **Pin to the left** (its main line always takes the first lane). Remembered per repository.
- **Commit signatures**: signed commits get a seal next to their SHA in History and a
  **Signature** badge in the commit details — ✔ Verified, untrusted / unknown key (amber), bad or
  revoked (red); hover for what it means. Checked with git (GPG, SSH, X.509) in the background.
- **Settings → Commit signing** (this repository or all): Off / GPG / SSH, pick the signing key,
  sign commits and tags by default, and for SSH the allowed signers file — **Add my key** makes
  your own SSH signatures show as verified.
- **Quick history edits** (History → right-click a commit of the current branch): **Edit
  message…**, **Squash into parent**, **Fixup into parent**, **Move up** / **Move down**, **Drop
  commit…**, and **Squash N selected…** for adjacent commits picked with ⌘/Ctrl-click or
  Shift-click. **Drag a commit row** to reorder it. Everything runs as a real `git rebase -i`
  (uncommitted changes stashed and put back), asks first when the commits are already pushed,
  and ⌘Z undoes it.
- **Absorb** (Changes → Staged files → **Absorb…**): each staged change goes into the commit of
  yours that last touched those lines, like `git absorb`. The plan shows every change and its
  target (untick what should stay staged); if it would conflict, nothing changes. ⌘Z undoes it.
- **Bisect** (History → right-click a commit → **Bisect**): mark a bad and a good commit and FoxGit
  checks out the commits to test — a banner with the steps left, **Good** / **Bad** / **Skip**,
  **Run command…** (`git bisect run` with your test script) and **Reset**, then the **first bad
  commit**. History rows are marked bad / good / skipped / testing.
- **Compare** (commit menu → "Compare with…", ⌘/Ctrl-click two commits → **Compare these two**,
  branch and tag menus, ⌘K): pick A and B (branches, tags, recent commits, or any SHA / `HEAD~2`).
  **Files** shows what B changed since it split from A (like a pull request) or every difference
  between them, with +/− counts and the diff; **Commits** lists what's only in B / only in A.
- **Browse files at a commit** (commit menu, **Browse files** in the commit details, branch and
  tag menus, Compare): the repository's tree as it was in that commit, with a filter, a viewer
  (line numbers, Markdown rendered) and per-file **History**, **Blame**, **Open**, **Save as…**
  and **Restore to working copy**.
- **Restore a file from a commit**: right-click a file of a commit in History (or a commit in the
  file-history window) → **Restore this version to working copy** (asks first when the file has
  uncommitted changes), **Restore version before this commit**, **Save this version as…** and
  **Open this version**. File history and blame can also start at any commit.
- **Drag a branch onto a branch** (sidebar, or the branch labels in the graph): **Merge** it in,
  **Rebase** it onto the target (checking out first when needed), or **Create pull request**
  when the repository is on GitHub.
- **Branch operations**: right-click a branch → **Rename…** (optionally on its remote too),
  **Push**, **Set upstream…** / **Unset upstream**. Remote branches: **Checkout as local tracking
  branch**, **Check out as new local branch…**, **Delete on origin…**.
- **Tags**: a click shows the tag's details (message, tagger, signature, target commit).
  Right-click: **Push tag**, **Push all tags**, **Delete on origin…**. **New tag** makes
  lightweight, annotated or signed tags and can push them right away.
- **Merge dialog**: merging asks how — **Default**, **Create merge commit** (`--no-ff`),
  **Fast-forward only** or **Squash** — with an editable message, the exact command, and a
  **conflict pre-check** computed in memory before anything runs ("✔ Merges cleanly", "×
  Conflicts in 2 files: …"). Cherry-pick, revert and rebase confirmations show the same check.
- **Worktrees**: a WORKTREES section in the sidebar (branch, uncommitted changes, locked,
  missing), **New worktree…** (opened as a tab), **Check out in new worktree…** on branches,
  **Lock** / **Unlock**, **Remove**, **Prune**. Checking out a branch that another worktree has
  explains why and offers to open that one.
- **Git Flow** (Repository → Git Flow): **Initialize…** (same settings as git-flow AVH), **Start
  feature / release / hotfix**, **Finish…** with every command listed first — no git-flow
  install needed. A finish stopped on a conflict goes on with **Continue finish**.
- **Stash, done properly**: the toolbar's **Stash** opens a dialog with a message, *Include
  untracked files*, *Keep staged changes* (`--keep-index`), *Only staged changes* (`--staged`) and
  *Only the picked files*. Click a stash in the sidebar for its changes and its untracked files,
  with **Apply**, **Pop** and **More ▾** (restore staged, **Create branch from stash…**,
  **Rename…**, **Copy as patch**, **Drop…**); right-click a file to restore just that file.
- **.gitignore helpers**: right-click an untracked file → **Ignore ▸** this file, all `*.ext`
  files, its folder, or the same *only for me*; a tracked file → **Stop tracking and ignore…**.
  Repository menu → **Edit .gitignore** and **Add .gitignore template…** (Rust, Node, Python, Go,
  Java, Swift, Unity, macOS, Windows, JetBrains, VS Code).
- **Patches**: commit menu → **Create patch…** and **Copy as patch**; Changes → right-click →
  **Copy diff as patch**. Repository menu → **Apply patch…**: see the files and commits it
  touches, then apply it to the working copy, the index, or **as commits** (`git am`), checked
  with `git apply --check` first.
- **Commit box extras**: the **message template** (git's `commit.template`, or one per
  repository), **✚ Co-author** (`Co-authored-by:` trailers from people in the history), a
  **Conventional Commits** row (type, scope, breaking !) and **Options ▾**: *Skip hooks*,
  *Sign-off*, *Sign this commit*, *Author…*.
- **Custom actions** (Settings → Custom actions): your own shell commands in the commit, file and
  branch menus, the Repository menu and the command palette, with `$REPO $SHA $BRANCH $FILE …`
  filled in (shell-quoted) and `$PROMPT` asking for a value. Output goes to the Git console or a
  terminal; teams can share actions in `.foxgit.yml`.
- **Submodules**: a SUBMODULES section in the sidebar with each submodule's state; right-click to
  **Initialize & update**, **Update to recorded commit**, **Update from remote**, **Sync URL**,
  **Change URL…**, **Open as tab** or **Remove submodule…**; **Add submodule…**. A submodule
  change in a diff shows "Submodule libs/ui: a1b2c3 → d4e5f6" with the commits in between, and
  repositories with uninitialized submodules offer to initialize them.
- **Git LFS** (Repository → Git LFS, and a GIT LFS sidebar section): **Track pattern…**, Untrack,
  **Fetch** / **Pull LFS objects**, **Install LFS hooks**, and **locks** (who locked what, **Lock
  (LFS)** / **Unlock** from a file's right-click menu). LFS pointer files show as "Git LFS object ·
  12.3 MB" in diffs, and the commit guard's big-file warning offers **Track \*.ext with LFS &
  stage again**.
- **Clone options** (Clone dialog → Options): branch, **shallow** (last N commits), **include
  submodules**, **partial clone** (`--filter=blob:none`) and **sparse checkout** of some folders,
  with the `git clone` command shown.
- **Sparse checkout…** (Repository menu, or the "sparse" pill in the status bar): pick the folders
  to check out, or turn it off. **Fetch full history** for shallow clones. Submodule, LFS and
  sparse commands are in the command palette too.
- **Six more agents**: Gemini CLI, Cursor CLI, OpenCode, GitHub Copilot CLI, Amp and Aider sit next
  to Claude Code, Codex and Hermes in New chat, Retry with another agent and Review with… — chat
  and Terminal mode, model suggestions, profiles, and the install command when one is missing
  (New chat → **More agents**).
- **Custom agents** (Settings → Custom agents): any other command-line agent — a command template
  with `{prompt}` `{model}` `{session}` `{cwd}` (no shell involved), a terminal command, its output
  format (Claude-compatible stream-json, other JSON lines or plain text) and environment variables.
- **Usage & plan limits**: tokens and cost per chat (in its header) and in **Agent usage**
  (toolbar chip, ◔ Usage on the board) per repository, agent and model. The chip shows how much of
  your plan you've used and when it resets — **Claude 5h · 62% · resets 14:20 │ Codex 41%** —
  amber over 75 %, red over 90 %, with a notification at 90 %. Read from local files only.
- **Images in prompts**: paste a screenshot (⌘V), drop image files or take one with 📷
  **Screenshot** (macOS) in a chat or in New chat. The image goes into the agent's copy (never
  committed) and is mentioned as `@path`.
- **Real "Needs you"**: Claude Code and Codex tell FoxGit when they wait for a permission or your
  answer, and when they're done — the chat moves to Needs you / Review on the board, turns yellow
  in the sidebar, and you get a notification while FoxGit is in the background. Your own Claude
  settings and Codex `notify` keep working.
- **Files tab in agent chats**: the files of the agent's copy as a tree with a filter and a
  preview (Markdown, pictures, text); **Open in editor**, **Reveal** and **Mention in prompt**.
- **Steps in agent chats** (☰ Steps under the message box): line up what the agent should do
  next — each step is sent when it finishes the one before ("write tests" → "run them and fix what
  fails" → "commit"). Reorder, edit or remove steps while it works; a step that fails, or Stop,
  pauses the rest until you press ▶. Steps are saved with the chat.
- **Empty agent chats**: New chat starts without a first message (**Open chat**) — its copy of the
  repository is made right away and the agent starts on your first message, which also names the
  chat. The model list has **Opus 5.5**, Sonnet 5.5, Haiku 5.5 and Fable 5.2, and New chat
  remembers the model you picked last for each agent.
- **Split panes in agent chats** (▥ Split in the chat header, or ⌘\ / Ctrl+\): Chat, Changes,
  Terminal and Files side by side in two or three resizable panes, each with its own tabs; drag a
  divider (double-click for even widths). The message box stays with the Chat pane, and every
  chat remembers its layout.
- **Automations** (Agents sidebar → Automations): agent runs on a schedule — "every 6h", "daily
  09:00 mon-fri", "weekly fri 17:30" (with a preview of the next runs) — on a repository with an
  agent, model, prompt and base branch; auto-test, draft PR, discard runs that changed nothing,
  read-only, catch up missed runs, a time limit. Four templates (bump dependencies, fix flaky
  tests, triage issues, update docs), Run now, and a run history with each run's changes, cost
  and last message. Every run is a normal agent chat; FoxGit has to be open for runs to start.
- **Linear** (Settings → Integrations → Linear, with a personal API key kept in the system
  keychain): Projects → Inbox → **Linear** lists the issues assigned to you or in your team's
  active cycle, filtered by state, with the description and comments. **✨ Ask an agent** starts
  an agent chat on the issue, on Linear's own branch name; **Copy branch name**, **Open in
  Linear**. Issue keys like `ENG-123` in commit messages are links in History.
- **ClickUp** (Settings → Integrations → ClickUp, with a personal API token kept in the system
  keychain): Projects → Inbox → **ClickUp** (or ⌘K → "ClickUp tasks") lists the tasks assigned to
  you — or everyone's — filtered by workspace, space, list, status and text, with a checkbox on
  every row. **Tick tasks and hand them to an agent**: **Do them one by one** (one chat works
  through them in the order you ticked them; the others wait as Steps and a failed one pauses
  the rest) or **Start them side by side** (a chat, copy and `cu/<id>-<name>` branch each). The
  first time a list's task starts, FoxGit asks which project it belongs to and remembers it (for
  the list or the whole space; change it in Settings). Each task's message has its description,
  checklist, subtasks and latest comments. **Writing back**, each a checkbox when you start: move
  the task to "in progress" (the status is picked per list), tick the checklist items the agent
  says it finished (exact matches only, never a guess), and a short comment when it's done
  (agent, branch, files changed) plus the pull request link once one is opened. A task's page
  has **✨ Ask an agent**, Copy branch name and Open in ClickUp; an agent chat shows the ClickUp
  tasks it works on in its header; `CU-…` task ids in commit messages are links in History.
- **`foxgit` command-line tool**: `foxgit status`, `foxgit diff [--file f]`, `foxgit log [--file
  f]`, `foxgit agent new --prompt "…"`, `foxgit agent list`, `foxgit pr new` drive the running
  FoxGit from scripts and AI agents (`--json` for machine-readable output), and `foxgit mcp` offers
  the same as an MCP server. Settings → Command-line tool puts `foxgit` on your PATH.

### Changed
- An agent chat's Chat / Changes / Files / Terminal tabs and its **split panes** (⌘\) are gone:
  the workbench shows the conversation with Changes / Files / Steps / Info and the terminals
  side by side. The old bottom bar moved: Merge / Push & PR / Discard / Open as tab → the
  header's Review & merge ▾ and the inspector's footer; snippet chips → `/` in the composer;
  Plan mode → Chat | Plan; Auto-test / Auto PR → ⚙; Attach file → 📎 (or `@`); Screenshot → 📷;
  Steps → the tray over the composer and the inspector's Steps tab; Open in editor → ⋯.
- The Changes diff of a chat is read on a thread (the inspector shows it all the time).

### Fixed
- A project's ClickUp Tasks page showed no tasks until one of their Lists was linked to the project —
  which needed a task on screen. Lists not linked to any project now show there too, with **Link
  “List” here**, and the start bar's "Which project?" offers **Use <project>** in one click.
- Clicking a project in the rail sometimes did nothing: the squares shared widget ids with the row
  below, and pressing inside the rail started a drag-scroll.
- The hunk headers of a chat's Changes diff are blue again.
- On Linux and Windows the Ctrl+Shift navigation shortcuts no longer fire while you type in a
  text field or a terminal.
- Home's ClickUp list: a click on a task opens it; only its checkbox ticks it.
- Codex chats failed with codex-cli 0.172 and later (it dropped `--full-auto`): FoxGit now runs
  `codex exec --sandbox workspace-write`, and replies continue the same Codex thread (`exec resume
  <id>`) instead of starting over.
- Apply patch misread the mail signature at the end of `git format-patch` files.
- Restoring a file at a commit treated file names with `[` `]` as patterns (now
  `--literal-pathspecs`).
- The diff header no longer spills past the panel when its buttons don't fit: the path moves to
  its own row.
- ⌘Z (Undo) after rewording an older commit now finds the start of the rebase.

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
