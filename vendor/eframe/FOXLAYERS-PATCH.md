# eframe 0.37.0 — FoxLayers patch

Upstream eframe 0.37.0 with one change, in `src/native/run.rs` (`new_events`):
`check_redraw_requests` runs inside `event_loop_context::with_event_loop_context`.

Why: while FoxLayers' main window is hidden (closed into the menu bar) or minimized, eframe
paints it directly from `check_redraw_requests` (no `RedrawRequested` comes for it). That path
had no event loop set, so an immediate viewport made in such a pass (the floating status'
speech bubble / panel / chat window, the menu bar's quick panel) never got a window and egui
panicked: "egui backend is implemented incorrectly - the user callback was never called"
(FoxLayers 0.7.4 crashed this way). Every other winit handler in `run.rs` already sets it.

On an egui / eframe upgrade: port the patch, or drop `vendor/eframe` and its
`[patch.crates-io]` line if upstream fixed it (check that `new_events` sets the event loop).
