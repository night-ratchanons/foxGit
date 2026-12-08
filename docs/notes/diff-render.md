# diff-render — notes for the integrator

Branch `feat/diff-render` (base `bb39734`). Syntax highlighting, side-by-side diff, diff options.

## (a) CHANGELOG — `## [Unreleased]` → `### New`

```markdown
- **Syntax highlighting** in diffs (working copy, commits, stashes), file history, blame and the
  quick-edit window — TypeScript / TSX, Vue, Svelte, Rust, TOML, Python, Go, CSS, Dockerfile and
  ~200 more languages. Each side of a diff is coloured from the whole file, so a hunk inside a
  long comment or string is right; the word-diff highlights stay on top. Colours are made for
  the green / red rows of both themes. Settings → Diff → Syntax highlighting turns it off.
- **Side-by-side diff**: the Unified | Split toggle in the diff header shows the old file on the
  left and the new one on the right, line by line, with one scroll. Staging works the same:
  hunk buttons on the hunk rows, click or drag removed lines on the left and added lines on the
  right, then Stage / Unstage / Discard lines. Remembered for every diff (History, stashes, file
  history too).
- **Diff options** (⋯ in the diff header, and Settings → Diff): **ignore whitespace** (at end of
  line, changes in amount, or all), **show whitespace characters** (· spaces, → tabs, trailing
  whitespace and `CR` line endings marked) and **tab width** 2 / 4 / 8. While whitespace is
  ignored the diff isn't the real one, so hunk / line staging is off (a note says so; stage or
  discard the whole file).
- The diff header puts the file path on its own row when the window is narrow instead of
  squeezing it out.
```

## (b) CLAUDE.md additions

Architecture table rows (after `src/diffview.rs` / `src/wordiff.rs`):

```markdown
| `src/highlight.rs` | Syntax highlighting: syntect (`fancy-regex`, pure Rust) + bat's syntax set (`two-face`), loaded once on a thread (`warm_up` from `diffopts::init`). Scopes → `Tok` classes → `tok_color(tok, dark, plain)` (GitHub Primer colours per theme). `detect` (file name → extension → first line), `highlight_lines` (state carried line to line, lines > 2000 chars plain), `compute_diff` (whole old / new file from `sides()` = libgit2 blobs / index / workdir, else the diff's own old / new streams; nothing for non-UTF-8), `for_diff` = per-`FileDiff::sig` cache, ≤ 2 jobs on threads, UI paints plain until ready; `text_lines` (blame), `TextHl` (quick-edit layouter: async, reuses colours of unchanged lines). Unit-tested. |
| `src/codeline.rs` | Paints one code line (diff / blame rows): `display` (tab stops, visible whitespace, byte map — pure, unit-tested), syntax-coloured `LayoutJob`, word-diff and trailing-whitespace fills under the text (positions from the galley), `CR` badge. `Look` = per-frame colours + options. |
| `src/splitdiff.rs` | Side-by-side diff: `pair_rows` (removed block ↔ following added block, padding, "\ No newline" on its line's side), `row_of_lines`, `select_rows` / `select_between` (column selection → the same `FileDiff::lines` indices as unified, so `build_patch` is unchanged) — pure + unit-tested; `show` (virtualized rows, shared horizontal offset + bar, `diffview::hunk_buttons`, optional `Staging`). |
| `src/diffopts.rs` | Diff options (global, `Saved::diff`): `DiffPrefs` {split, ignore_ws, show_ws, tab_width, syntax} behind `get()` / `set()`; `Whitespace` → libgit2 options (`Repo::diff_with`); `HeaderRow` (diff header: path + buttons, two rows when narrow, view controls at the far right), `header_controls` (Unified/Split icons + ⋯ menu), `settings_grid` (Settings → Diff), `ignored_note`, `sync` (reload a diff read with another whitespace mode). Integration-tested on a temp repo. |
```

Key conventions (append):

```markdown
- **Diffs for staging must be exact.** `Repo::diff` is the real diff; `Repo::diff_with(…, ws)` may leave whitespace out (`FileDiff::ignore_ws`). `diffview::partial_mode` refuses hunk / line staging on such a diff — keep that check if you add other partial operations.
- Code text in diff / blame rows goes through `codeline::paint` (tab width, visible whitespace, syntax colours, word diff); syntax colours come from `highlight::for_diff` (never highlight on the UI thread).
- Several `theme::segmented` controls in one window need their own id scope (`ui.push_id`), their ids come from `ui.scope_id()`.
```

`FOXGIT_DEMO` list (Testing section) — add:

```markdown
`diff:<flags>` (flags joined by `+`: `split` / `unified`, `ws` = show whitespace, `eol` / `amount` / `ignore` = ignore whitespace, `tab2` / `tab8`, `nosyntax`, `light` = light colours in the diff pane, `menu` = the ⋯ menu open, `file=<path>` = a working-copy file, `commit=<rev>:<path>`, `sel` = two lines picked), e.g. `diff:split+file=src/cart.rs`, `diff:split,filehist:src/cart.rs`
```

Screenshot repo (not committed; the shared `scripts/demo-repos.sh` was left alone so other
packages' screenshots don't change): `/tmp/fg-dr-demo/make-diff-demo.sh <dir> [commit]` made a
repo with Rust / TS / CSS changes, tabs, trailing whitespace, CRLF and a multi-line comment
around a hunk. Worth adding to `scripts/demo-repos.sh` as a `diff-demo` repo later (copy below).

<details><summary>diff-demo script</summary>

```bash
git init -q -b main "$ROOT/diff-demo" && cd "$ROOT/diff-demo" && mkdir -p src
printf '//! Shopping cart.\nuse std::collections::HashMap;\n\n/* A cart keeps the quantity of every product.\n   Prices are in satang (1/100 baht) so totals\n   never have rounding errors. */\npub struct Cart {\n    items: HashMap<String, u32>,\n}\n\nimpl Cart {\n    pub fn add(&mut self, sku: &str, qty: u32) {\n        *self.items.entry(sku.to_string()).or_insert(0) += qty;\n    }\n}\n' > src/cart.rs
printf 'export function price(p) {\n\treturn p.toFixed(2)\n}\n\nexport const label = "Total"\n' > src/format.ts
printf 'body {\r\n  margin: 0;\r\n  color: #222;\r\n}\r\n' > src/site.css
git add -A && c "Mali" "Cart, formatting and styles"
sed -i.bak 's/+= qty;/+= qty.min(99);/' src/cart.rs && rm src/cart.rs.bak
printf 'export function price(p, cur = "THB") {\n\treturn `${p.toFixed(2)} ${cur}`  \n}\n\nexport const label  =  "Total"\n' > src/format.ts
printf 'body {\r\n  margin: 0;\r\n  color: #333;\r\n}\r\n' > src/site.css && git add src/site.css
```
</details>

## Dependencies

- `syntect 5.3` (MIT), `default-features = false`, features `parsing` + `regex-fancy` — no onig,
  no C code, no built-in themes (FoxGit maps scopes itself).
- `two-face 0.5` (MIT OR Apache-2.0), `default-features = false`, feature `syntect-fancy` —
  bat's syntax set (the fancy-regex dump, ~0.96 MB embedded). Chosen over syntect's
  `default-syntaxes` because those lack TypeScript / TSX, TOML, Vue, Svelte, Dockerfile, Kotlin,
  Swift, SCSS, .env … — the languages FoxGit users diff most.
- Pulls in `fancy-regex`, `bincode` 1, `fnv`, `walkdir` (`flate2`, `regex-syntax`, `serde` were
  already in the tree). Estimated release binary growth ≈ 1.5–2 MB (≈ 1 MB syntax dump + code);
  not measured (debug builds only in this session).
- Startup: the syntax set is deserialized on a thread (`highlight::warm_up`); nothing waits for
  it on the UI thread. The first use of a big grammar (TypeScript) compiles its regexes on the
  worker thread — a visible delay in debug builds only.
- **Run `python3 scripts/third-party-licenses.py > THIRD-PARTY-LICENSES.txt` once after merging**
  (not done on this branch to avoid conflicts with the other packages' dependency changes).
  bat's individual syntax licenses are listed by two-face (`acknowledgement` feature) if they
  ever need to be shipped too.

## Shared files touched (for merge planning)

- `Cargo.toml` / `Cargo.lock`: the two dependencies above.
- `src/main.rs`: `mod codeline; mod diffopts; mod highlight; mod splitdiff;`.
- `src/git.rs`: `FileDiff` + fields `sig: u64`, `ignore_ws: diffopts::Whitespace` (Default-able,
  `FileDiff { .., ..Default::default() }` still works); `Repo::diff` now delegates to new
  `Repo::diff_with(target, context, ws)` (signature of `diff` unchanged); 2 lines at the end of
  `diff_with` set `ignore_ws` / `sig`. No new `Op`.
- `src/diffview.rs`: `Partial` / `PartialOp` → `pub(crate)`; `partial_mode` refuses
  `ignore_ws` diffs; header `Sides::new().shrink_left().truncate()` → `diffopts::HeaderRow`
  (same closures, same indentation); `diffopts::sync` / `ignored_note` calls; empty-diff text;
  split early-return branch before the unified body; unified text painting → `codeline::paint`;
  the inline hunk-button block moved into `pub(crate) fn hunk_buttons` (used by split view).
- `src/app.rs`: `Saved::diff` (`#[serde(default)]`), `diffopts::init(saved.diff)` in `new`,
  `diff: diffopts::get()` in `save`, `RepoTab::reload_diff` uses `diff_with(…, prefs.ignore_ws)`.
- `src/app/settings.rs`: `heading(ui, "DIFF"); crate::diffopts::settings_grid(ui);` (after
  Appearance).
- `src/app/commands.rs`: one `demo_hook` arm `"diff" => crate::diffopts::demo(…)`.
- `src/filehist.rs`: `Blame::syntax`, `blame_colored` loader, highlighted blame rows; file
  history diff: reload on whitespace-mode change, view controls in its header, split view,
  highlighted + word-diff unified rows.
- `src/editor.rs`: `EditState::hl` + `TextEdit::layouter`.

New `Saved` field: `diff: DiffPrefs` (all fields `#[serde(default)]`; old state loads — tested).
New `Op` variants: none. New FOXGIT_DEMO value: `diff:<flags>`.

## (c) Limitations / follow-ups

- The **agent review Changes tab** (`agent_review.rs`) has its own renderer (no diffview
  painting), so it isn't highlighted yet. Easy follow-up: build `DiffLine`s from its rows and
  call `highlight::compute_diff(…, None, Some(worktree file), …)` through a small cache like
  `for_diff`, then paint with `codeline::paint`. The PR Files tab (`hub/review.rs`) is untouched.
- Syntax colours appear a moment after the diff (worker thread); very large diffs (30 k lines)
  take longer. Whole-file mode only up to 1 MB per side; beyond that the diff's own lines are
  highlighted as two streams (state starts at the first hunk).
- In split view each column scrolls horizontally together (one offset); there is no per-column
  scroll or line wrapping. Narrow panels make split view cramped — Unified is the default.
- Line selection in split view follows the unified rules: a drag adds the anchor column's
  changed lines of the rows passed over; shift-click across columns picks both sides.
- `columns()` counts characters, so content width estimates are approximate for wide CJK /
  combining Thai characters (only affects the horizontal scroll extent).
- `tab_width` / whitespace markers don't apply to the quick-edit window (it must keep the
  buffer's characters 1:1 for the cursor).
- No keyboard shortcut / palette command for Unified ↔ Split yet (palette.rs was left alone).
