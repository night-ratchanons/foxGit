# epaint 0.37.0 — FoxLayers patch

This is epaint 0.37.0 from crates.io (MIT OR Apache-2.0, https://github.com/emilk/egui) with one
fix, used through `[patch.crates-io]` in the project's `Cargo.toml`.

**The bug:** epaint keeps `row.glyphs.len() == char_count` (all cursor / selection code relies
on it) only when a shaped cluster has *fewer* glyphs than characters. Thai "ำ" (SARA AM) is
shaped into two glyphs (NIKHAHIT + SARA AA), so every "ำ" added a glyph: the text cursor, the
selection and clicks landed one letter early for each "ำ" before them (the cursor at the end of
"ทำ หกฟหกๆไกๆไก" was drawn on the "ไ" before the last "ก"). Lao AM and Indic split vowels are
the same shape. Still there in epaint 0.38.0.

**The fix** (search for "FoxLayers patch"):

- `text_layout_types.rs`: `Glyph::extra: Option<ExtraGlyph>` — a second glyph (`dx` from the
  glyph's position + its `UvRect`) drawn with it.
- `text_layout.rs`: `layout_shaped_run` collects each cluster's glyphs and `emit_cluster` pushes
  them with exactly one glyph per character: continuation glyphs as before when there are fewer,
  and when there are more, each surplus glyph rides along with the glyph before it as `extra`
  (its advance added); every glyph's `chr` is its own character of the cluster.
  `tessellate_glyphs` draws `extra` right after its glyph (so a selection recolours both).

Tested by `theme::tests_thai` in the app. When egui is upgraded: if upstream fixed it, drop
`vendor/epaint` and the `[patch.crates-io]` entry; otherwise copy the new epaint here and port
the three changes above.
