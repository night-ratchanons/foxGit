# staging-preview — notes for the integrator

Branch `feat/staging-preview` (base `bb39734`). Five features, one commit each (plus this note).

## (a) CHANGELOG — `### New` bullets for `[Unreleased]`

- **Line staging for new and deleted files**: untracked, newly added and deleted text files show
  their content as hunks too — stage, unstage or discard single lines or hunks of them like a
  modified file. Staging some lines of a new file adds a file with just those lines; staging
  some removed lines of a deleted file keeps the rest in the index; picking every line stages /
  unstages / discards the whole file. Byte-exact (CRLF, no final newline, non-UTF-8 text, the
  executable bit). Conflicted files are still resolved as a whole.
- **Changes as a tree**: a **List | Tree** switch above the Staged list groups the staged and
  unstaged files by folder (single-child folders on one row, like `src/api/middleware/`), with
  file counts, expand / collapse, and stage / unstage / discard of a whole folder from its
  button, its hover **Discard…** or its context menu (Expand all / Collapse all). Picking several
  files and ↑ / ↓ work in the tree too. The choice is remembered.
- **Image diff**: changed pictures (png, jpg, gif, webp, bmp, ico) are shown as pictures instead
  of "Binary file" — **Side by side** (both at one scale, with their dimensions and the file size
  change), **Swipe** (drag across the picture) and **Onion skin** (fade the new version over the
  old). Added and deleted pictures show the one side. Works in Changes, History and stashes.
- **Markdown preview**: a **Diff | Preview** switch above the diff of a Markdown file renders
  the new version.
- **Files tab in agent chats**: the files of the agent's copy as a tree with a filter box and a
  preview (Markdown rendered, pictures, text with line numbers); **Open in editor**, **Reveal**
  and **Mention in prompt** (puts `@path` into the message box). It refreshes when the agent
  finishes a turn.
- Picked diff lines now survive a refresh that changes nothing (switching back to FoxGit, the
  file watcher).

## (b) CLAUDE.md additions

Architecture table — new rows:

| File | Responsibility |
|---|---|
| `src/partial.rs` | Hunk / line staging for **new** (untracked / added) and **deleted** files: `shape` (diff is all `+` / all `-`, regular file — uses `FileDiff::delta` / `modes`), `plan` → `Plan::Whole` (every line picked → `Op::Stage` / `Unstage` / `Discard`) or `Plan::Apply { patch, cached }`: a *create* patch (`new file mode`, only the picked lines) where the target has no file, a *remove* patch (whole file, picked lines dropped) where it has; never reversed. `action` = the UI glue used by `diffview::partial_op`. `unchanged` keeps `line_sel` over a no-op refresh (`RepoTab::reload_fast`). Pure + unit-tested; integration tests in git.rs. Also the dev `FOXGIT_DEMO` keys of this package (`demo`). |
| `src/filetree.rs` | Changes lists as a tree: `rows` (pure: folders first, single-child chains compacted, counts, collapsed set), `all_folders`, `is_under` — unit-tested; `show` = the tree inside the Staged / Unstaged scroll areas (uniform `ROW_H` rows, only visible ones painted, folder stage / unstage / discard, ↑ / ↓), `toggle` (List \| Tree, `Saved::changes_tree` via `tree_mode` / `set_tree_mode`), `mini_segmented` (22 pt segmented control). |
| `src/imagediff.rs` | Image diff for png/jpg/gif/webp/bmp/ico (`diff.binary` + extension; SVG / LFS pointers stay text): Side by side / Swipe / Onion skin. `Images` = app-wide texture cache in egui memory (`images(ctx)`), keyed by blob id (`FileDiff::oids`; working files hashed), loaded + decoded (`image` crate) on threads, limits `MAX_BYTES` 50 MB / `MAX_SIDE` 8192 px, textures ≤ 4096 px / GPU max, ≤ 24 pictures / 384 MB. Format sniffing, sizes, fit / swipe / onion math unit-tested. |
| `src/preview.rs` | Shared file preview: `Content` (Markdown / Image / Text / Binary / TooLarge / Missing), `file` (working file → Content), `from_bytes`, `show` (markdown.rs, imagediff's cache, virtualized text with line numbers). `diff_toggle` / `diff_body` = Diff \| Preview above a Markdown file's diff (new version; last one for a deletion). |
| `src/agents/files.rs` | Files tab of an agent chat (`Pane::Files`, state in `Extra::files`): `git ls-files -z -co --exclude-standard` on a thread (`list_files` / `parse_ls_files`, tested), filter (`filtered`), tree from `filetree::rows`, preview (preview.rs), Open in editor / Reveal / Mention in prompt (`FilesAction::Mention` → `@path` into the chat input). Re-read when the tab opens, when a turn ends, on ↻. |

Edit existing rows:
- `src/git.rs`: mention `FileDiff::delta` / `modes` / `oids` (delta kind, git file modes and blob ids of both sides, filled by `Repo::diff`).
- `src/agents.rs`: "Chat / Changes / **Files** / Terminal tabs".
- `src/diffview.rs`: "… + hunk/line staging UI (new / deleted files through `partial.rs`); pictures → `imagediff::show`, Markdown Preview → `preview::diff_body`."

Key conventions — add:
- Line staging of new / deleted files never uses `git add -N`: `partial.rs` builds one self-contained patch (`git apply [--cached]`, not reversed) so a failure changes nothing.
- Pictures for any view go through `imagediff::images(ctx)` (one decode + texture per blob id); previews through `preview::show`.
- The per-file context menu of the Changes lists is `views::file_menu` (list and tree share it) — add file menu items there.

Testing — `FOXGIT_DEMO` values (debug builds), all handled by `partial::demo` from one arm in `demo_hook`:
- `diff:<path>` / `staged:<path>` — show that working-copy diff in Changes; `lines:<from>-<to>` — pick those diff lines (indices into the diff, inclusive) for line staging.
- `commit:<rev>` + `cdiff:<path>` — a commit in History and one of its files (image diff of a commit).
- `tree` — Changes lists as trees.
- `imgdiff:side|swipe|onion` — image diff mode (with `diff:<picture>`).
- `preview` — Markdown Preview on (with `diff:<file.md>`).
- `light` — light theme for this run (only the panels that read the theme each frame; the tab strip / toolbar stay dark).
- `agentsfake:files` — the Files tab of the fake agent chat; `agentfile:<path>` opens a file in it, `agentfilter:<text>` fills the filter.

Known limits — replace the first line with:
- Hunk/line staging for modified, new (untracked / added) and deleted text files; conflicted files, symlinks and binaries are staged whole.

## (c) Limitations / follow-ups

- **Line staging**: renamed and type-changed files, symlinks and binaries stay whole-file. Partial staging of a new file whose diff is truncated
  (> 30 000 lines) is disabled, as for modified files.
- **Discard lines of a deleted file** restores just the picked lines into a new file (the
  literal reverse of "these lines were removed"); picking all lines restores the file with
  `git checkout`.
- **Tree view**: expand / collapse state lives in egui memory (per repository and list) for the
  session, not across restarts. Keyboard: ↑ / ↓ only (no ← / → to fold). The list view still has
  no keyboard navigation.
- **Image diff**: GIF shows the first frame only; ICO shows the image the decoder picks (the
  largest). Pictures are drawn at one point per pixel (a 2× display shows them at their CSS
  size, like a browser). No zoom / pan, no pixel-difference highlight mode. Swipe / Onion centre
  both pictures in the larger one's box. EXIF orientation of JPEGs is not applied.
- **Markdown preview** uses markdown.rs (no images, no HTML; `<http://…>` autolinks are dropped
  as tags). Preview is the new version only (no rendered side-by-side).
- **Files tab**: `git ls-files` lists tracked files that were deleted in the agent's copy too
  (their preview says "isn't there any more"). The list is not watched live while the agent
  works — it refreshes at the end of each turn (and on ↻ / tab switch).
- **Seams for other packages**: diff-render rewrites diffview painting — my diffview edits are
  `partial_mode` (by_line filter), the top of `partial_op` (one `if` into `partial::action`), the
  `partial` line (`.filter(|_| !preview::previewing(..))`) and two lines before the binary
  check (`preview::diff_toggle`, `preview::diff_body || imagediff::show`). working-copy adds
  "Ignore ▸" to the file context menu: that menu is now `views::file_menu` (moved out of the two
  closures in `file_status_view`), so their item goes there and shows in both list and tree.

## Dependency

- `image = { version = "0.25", default-features = false, features = ["png", "jpeg", "gif", "webp", "bmp", "ico"] }`
  — `image` 0.25 was already in the tree (eframe/arboard, png + tiff); this adds the decoders:
  new crates `gif` (MIT/Apache-2.0), `image-webp` (MIT/Apache-2.0), `color_quant` (MIT);
  `zune-jpeg` / `weezl` were already locked. Estimated release-binary growth ≈ 0.3–0.5 MB
  (jpeg + webp + gif decoders; not measured — release builds were off-limits here).
  `THIRD-PARTY-LICENSES.txt` regenerated (re-run the script after merging other dependency
  changes).

## Saved / Op / shared-file summary

- New `Saved` field: `changes_tree: bool` (`#[serde(default)]`).
- No new `Op` variants (partial staging uses `Op::ApplyPatch` with `reverse: false`,
  `zero_context: false`).
- `FileDiff` fields: `delta: Option<ChangeKind>`, `modes: (u32, u32)`, `oids: (Option<Oid>, Option<Oid>)`; `git::delta_kind`.
