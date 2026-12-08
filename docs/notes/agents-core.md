# agents-core — notes for the integrator

Branch `feat/agents-core` (base `bb39734`). Four features: more agent CLIs + custom agents,
usage / cost / plan limits, images in prompts, a real "Needs you" from agent hooks.

## (a) CHANGELOG — `### New` bullets for [Unreleased]

- **Six more agents**: Gemini CLI, Cursor CLI, OpenCode, GitHub Copilot CLI, Amp and Aider sit next
  to Claude Code, Codex and Hermes in New chat, Retry with another agent and Review with… — chat
  mode with their JSON streams (Aider: plain text), Terminal mode with their own interface, model
  suggestions, profiles where the CLI has a config folder, and the install command when one is
  missing (New chat → **More agents**).
- **Custom agents** (Settings → Custom agents): any other command-line agent — a chat command
  template with `{prompt}` `{model}` `{session}` `{cwd}` (a `[ … ]` group is left out when its
  placeholder is empty; nothing goes through a shell), a terminal command, its output format
  (Claude-compatible stream-json, other JSON lines or plain text) and environment variables.
- **Usage & plan limits**: every agent turn's tokens (input / output / cache) and cost per chat
  (in the chat header) and in **Agent usage** (toolbar chip, ◔ Usage on the board): today /
  7 days / 30 days per repository, agent and model. The toolbar chip shows how much of your plan
  you've used and when it resets — **Claude 5h · 62% · resets 14:20 │ Codex 41%** — amber over
  75 %, red over 90 %, with a notification at 90 %. Read from local files only: Codex session
  logs (exact), Claude Code's own reports while a FoxGit chat runs (exact), and its session logs
  for the current 5-hour block and the week (estimate).
- **Images in prompts**: paste a screenshot (⌘V), drop image files or take one with
  📷 **Screenshot** (macOS) in a chat or in New chat — a thumbnail chip, × to remove. The image
  goes into the agent's copy (`.foxgit/attachments/`, never committed) and is mentioned as
  `@path`; Codex, OpenCode, Copilot and Aider also get it as a file argument.
- **Real "Needs you"**: Claude Code (chat and terminal) and Codex's interface now tell FoxGit
  when they wait for a permission or your answer, and when they're done — the chat moves to
  Needs you / Review on the board, turns yellow in the sidebar, and you get a notification
  "… needs your input" while FoxGit is in the background. Your own Claude settings and Codex
  `notify` keep working.

### Fixed (also worth a bullet)
- Codex chats failed with codex-cli 0.17x (`--full-auto` was removed): FoxGit now runs
  `codex exec --sandbox workspace-write`, and replies continue the same Codex thread
  (`exec resume <id>`) instead of starting over.

## (b) CLAUDE.md additions

Architecture table rows:

| File | Responsibility |
|---|---|
| `src/agents/clis.rs` | The newer agent CLIs: per-kind name / program / install hint / config env var / "run commands" note, headless command (`command`), terminal line (`interactive`), parsers (`parse_gemini`, `parse_cursor`, `parse_opencode`, `parse_copilot`, `parse_amp`; Aider = text), New chat helpers (`missing_menu`, `install_note`, `agent_cards`). **Verified locally**: Claude Code 2.1.330, Codex 0.172 (flags via `--help`; Codex `--full-auto` is gone → `--sandbox workspace-write`, `exec resume <id>`), Hermes (unchanged). **From docs/source only, untested** (not installed): Gemini CLI (`-o stream-json`, `-r`, `GEMINI_CLI_HOME`), Cursor CLI (`cursor-agent -p --output-format stream-json --force`, `CURSOR_CONFIG_DIR`; Cursor became "Grok Build" on 2026-11-30, the `cursor-agent` CLI still ships), OpenCode v2 (`opencode run --format json`, `OPENCODE_CONFIG_DIR`), Copilot CLI (`copilot -p --output-format=json`, `COPILOT_HOME`; JSON shapes from the SDK schema + a third-party capture), Amp (`amp -x --stream-json`, Claude-compatible; `threads continue <T-id>`), Aider (text). |
| `src/agents/custom.rs` | Custom agents (`AgentKind::Custom(id)`): global registry (`set` / `list` / `get`, names interned for `&'static str`), template expansion (`expand`: shell-like split, single-pass placeholders, `[ … ]` optional groups, no shell), `CustomAgent::command` / `terminal_line`, Settings section (`settings_ui` + editor window). Persisted in `Saved::custom_agents`. |
| `src/agents/attach.rs` | Images in prompts: staging folder `<app data>/attachments`, mentions `@.foxgit/attachments/<file>` (`mentions`, `images_in`), `prepare` (spawn_run copies mentioned files into the worktree, adds `.foxgit/` — and `.aider*` for Aider — to `info/exclude`), `stage_image` (egui `Event::PasteImage` → PNG), `stage_file` (drops / screencapture), `strip` (chips + 📷 Screenshot + paste/drop under a message box), `thumbs` (chat history). |
| `src/agents/meter.rs` | Per-chat usage: `Ev::Usage` → `Task::x.tokens` + `usage::record`, `Ev::Limit` → `usage::observe_claude`, the header's token badge. |
| `src/agents/hooks.rs` | "Needs you" from the agents: localhost TCP + token server (`start`, `FOXGIT_HOOK_PORT/TOKEN/TASK` added by `workspace::env`), `foxgit --agent-hook` helper (`client_main`, first thing in `main`), Claude `--settings` file with UserPromptSubmit / PermissionRequest / Notification / Stop hooks (`claude_settings`, `claude_args`), Codex `-c notify=[…]` chaining the user's notify (`parse_notify`, `codex_notify_arg`), `terminal_line`; `Agents::poll_hooks` / `on_hook`, `Task::hook_column` / `row_status` / `hook_label`. |
| `src/usage.rs` | Usage & plan limits: `Tokens` / `Turn` / `Record`, the ledger file `<app data>/usage.jsonl` (90 days, never written in tests), `summarize`; parsers `claude_log_line` (dedupe by message id + request id), `codex_log_line` (token_count `rate_limits`), `claude_rate_limit` (stream-json `rate_limit_event`), `claude_turn` / `codex_turn`; ccusage-style 5-hour `blocks`; incremental `ClaudeScan`, `codex_latest` (newest files, read backwards); `sources` (default config dirs + Claude/Codex profiles); worker thread (60 s / after a turn); `Usage` = toolbar chip (`chip`), window (`window`), 90 % notifications (`poll`); exact Claude windows remembered in `<app data>/usage-limits.json`. Prices for the estimate in `claude_price`. |

Conventions:

- **AgentKind has 9 built-ins + `Custom(u16)`.** Use `AgentKind::all()` (not `ALL`) where an
  agent can be picked; per-kind knowledge goes in `clis.rs` (no new `match` on `AgentKind`
  elsewhere). Custom agents are read through `custom::get(id)`.
- Agent output → chat events stays in `parse_line`; new per-turn usage is `Ev::Usage(Turn)`,
  plan windows `Ev::Limit(Window)`. For Claude, the cost travels in `Ev::Usage` when the result
  has usage (then `Ev::Result.cost` is `None`) — counted once in `Task::add_usage`.
- Plan limits only from **local, read-only** files (no undocumented endpoints, no keychain).
- Every process of a chat has `FOXGIT_HOOK_*` env (empty before `hooks::start`, e.g. in tests).
  Claude runs get `--settings <app data>/hooks/claude-settings.json` — never edit
  `~/.claude/settings.json`.
- Attachments are mentioned as `@.foxgit/attachments/<file>`; `attach::prepare` runs in
  `spawn_run` before the agent.

FOXGIT_DEMO values (add to the Testing section):
`usage[:window]` (made-up limits + ledger, chip; `:window` opens Agent usage),
`customagent` (Settings with a sample custom agent, its editor open),
`images[:new]` (an image in a chat's history and message box / in New chat),
`needsyou[:chat|changes|terminal]` (board with one terminal chat waiting for a permission and
one working in its terminal; with a pane: that chat).

Testing notes: `cargo test real_usage_logs -- --ignored --nocapture` reads this computer's
Claude Code / Codex logs (read-only) and prints what the chip would show (first read of ~1.2 GB
of Claude logs ≈ 4.4 s in a debug build, then ~13 ms incremental).

## (c) Limitations / follow-ups

- **Untested CLIs**: Gemini, Cursor, OpenCode, Copilot, Amp, Aider aren't installed here; their
  flags and JSON shapes come from docs / source / a third-party capture (tests use those sample
  lines). Cursor CLI may switch itself to Grok Build ("grok" channel) — then its stream may
  differ; a `grok` agent isn't added. OpenCode v1 (sst) shapes aren't handled specially. Copilot
  reports no token counts (only premium requests, shown as a note). Amp's `--dangerously-allow-all`
  is from its SDK source (undocumented flag). Amp and Aider have no documented "start the
  interface with a first message" — Terminal mode opens them empty.
- Aider: no session ids — follow-ups use `--restore-chat-history`; its `.aider*` files are kept
  out of git through `info/exclude`.
- Claude plan %: exact only after a FoxGit Claude chat ran (Claude Code reports
  `rate_limit_event` in stream-json; the `utilization` scale is undocumented — 0–1 assumed, >1
  taken as a percent). Otherwise the chip shows the 5-hour block's tokens (estimate, labelled).
  `resetsAt` assumed to be unix seconds.
- The 5-hour block estimate follows ccusage (block starts at the hour of its first message);
  Anthropic's real window may start differently. Cost is API-equivalent from a built-in price
  table (`usage::claude_price`).
- Hooks: Claude Code hooks fire for terminal (TUI) sessions; in headless `-p` runs only
  PermissionRequest / Stop can fire (Stop is ignored while FoxGit's own run is going). Codex has
  no "approval requested" notify — only turn-complete. Gemini / Cursor / OpenCode / Copilot
  hooks aren't wired (Gemini and Cursor have hook systems; a follow-up could add them).
- Clipboard images: egui sends `Event::PasteImage` only when the clipboard has no text (copying
  an image in a browser often includes a URL as text → that pastes the text). 📷 Screenshot is
  macOS only (`screencapture -i`). Thumbnails are drawn for PNG only (other formats: 🖼 chip).
- Persistence: `AgentKind::Gemini…/Custom(id)` in app.ron can't be read by an older FoxGit
  (a downgrade would start with default saved state).
- Not done: a palette command for Agent usage (left out to keep palette.rs untouched — one
  `Cmd` + `crate::usage::request_open()` would do it).

## Shared files touched (for merge conflicts)

- `src/agents.rs`: `AgentKind` (variants, `ALL` → 9, `all()`, `name/program/install_url/find`
  delegate to `clis`, `command_fork` Codex arm + `other =>`, `interactive_line` custom/new kinds
  + Codex resume, `can_resume`), `Ev::{Usage, Limit}`, `parse_line` (text agents, `other =>`),
  `parse_claude` (rate_limit_event, usage/cost), `parse_codex` (turn.completed), `Extra`
  (`tokens`, `hook`), `SavedTask.tokens`, `RowInfo.needs` (+ `row_status()` in `rows_for` /
  `all_rows`), `Agents::new` / `saved`, `installed()`, `empty_view` (cards → `clis::agent_cards`),
  `board` (◔ Usage button, `hook_column` in `column`), `open_new` / `edit_draft` (`all()`),
  `new_chat_dialog` (wrapped agent row + `missing_menu`, `install_note`, `run_note`,
  `attach::strip`), `task_view` (`modal`, header `usage_badge` + `hook_label`, input focus →
  `attach::strip`, `all()` in Review/Retry menus), `board_card` (`hook_label`), `chat_line`
  (`attach::thumbs`), `Task::send` (hook reset), `poll_review` (Usage arm), `Task::apply`
  (Usage/Limit arms), `open_agent_terminal` (`hooks::terminal_line`), `spawn_run`
  (`attach::prepare`, `hooks::claude_args`); test `headless_commands_carry_model_plan_and_permissions`
  (Codex assertion updated).
- `src/agents/workspace.rs`: `env()` adds `hooks::env(id)`.
- `src/app.rs`: `Saved.custom_agents`, `FoxGitApp.usage`, `new()` (custom::set, prune staging,
  hooks::start, Usage::new), `logic()` (usage.poll, usage.refresh, poll_hooks), `toolbar()`
  (`self.usage.chip(ui)`), `ui()` (`self.usage.window(&ctx)`), `save()`.
- `src/app/settings.rs`: two `AgentKind::all()` uses, one `custom::settings_ui(ui)` line.
- `src/app/commands.rs` `demo_hook`: arms `usage`, `needsyou`, `customagent`, `images`.
- `src/views.rs` `agents_sidebar`: `r.needs` → yellow "needs your input".
- `src/prompts.rs`: `models()` arms, `Profile::env_var` → `clis::config_env`, `env()` skips "".
- `src/main.rs`: `mod usage;`, `agents::hooks::client_main()` before askpass.

New dependencies: none (PNG via the existing `png`, clipboard images via egui-winit's arboard).
New `Saved` fields: `custom_agents`. New files in app data: `usage.jsonl`, `usage-limits.json`,
`hooks/claude-settings.json`, `attachments/`.
