//! Images in prompts: pasted (⌘V with an image on the clipboard), dropped onto the chat or the
//! New chat dialog, or taken with 📎 Screenshot. Each one is saved in a staging folder
//! (`<app data>/attachments`) and mentioned in the message as `@.foxgit/attachments/<name>`;
//! just before the agent runs, the mentioned files are copied into its worktree, where
//! `.foxgit/` is excluded through `info/exclude` (never committed). Claude Code, Gemini, Cursor
//! read `@path` mentions; Codex (`-i`), OpenCode (`-f`), Copilot (`--attachment`) and Aider get
//! the files on the command line too.

use std::path::{Path, PathBuf};

/// Where attachments live inside an agent's worktree.
pub const DIR: &str = ".foxgit/attachments";

const IMAGE_EXT: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic"];

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXT.contains(&e.to_lowercase().as_str()))
}

/// The staging folder (files wait here until a worktree exists).
pub fn staging_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("foxgit-test-attachments");
    }
    eframe::storage_dir(crate::DATA_DIR)
        .unwrap_or_else(std::env::temp_dir)
        .join("attachments")
}

/// `.foxgit/attachments/…` paths mentioned in a message (in order, once each).
pub fn mentions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let needle = format!("@{DIR}/");
    let mut rest = text;
    while let Some(i) = rest.find(&needle) {
        let after = &rest[i + 1..];
        let end = after
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ',')
            .unwrap_or(after.len());
        let path = after[..end].trim_end_matches(['.', ';', ':']);
        if path.len() > DIR.len() + 1 && !out.iter().any(|p| p == path) {
            out.push(path.to_string());
        }
        rest = &after[end..];
    }
    out
}

/// Image files mentioned in a prompt that exist in the worktree (absolute paths).
pub fn images_in(prompt: &str, cwd: &Path) -> Vec<PathBuf> {
    mentions(prompt)
        .into_iter()
        .map(|m| cwd.join(m))
        .filter(|p| is_image(p) && p.is_file())
        .collect()
}

/// Before a run: copy the staged files the prompt mentions into the worktree and keep them
/// (and `extra` patterns, e.g. Aider's `.aider*`) out of git. Returns how many were copied.
pub fn prepare(worktree: &Path, prompt: &str, extra: &[&str]) -> usize {
    let wanted = mentions(prompt);
    let mut patterns: Vec<&str> = extra.to_vec();
    if !wanted.is_empty() {
        patterns.push(".foxgit/");
    }
    if !patterns.is_empty() {
        exclude(worktree, &patterns);
    }
    let staging = staging_dir();
    let mut n = 0;
    for rel in wanted {
        let dest = worktree.join(&rel);
        let Some(name) = Path::new(&rel).file_name() else {
            continue;
        };
        let src = staging.join(name);
        if dest.exists() || !src.is_file() {
            continue;
        }
        if let Some(d) = dest.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::copy(&src, &dest).is_ok() {
            n += 1;
        }
    }
    n
}

/// Add patterns to the repository's `info/exclude` (shared by all its worktrees), once.
pub fn exclude(worktree: &Path, patterns: &[&str]) {
    let Ok(repo) = git2::Repository::open(worktree) else {
        return;
    };
    let file = repo.commondir().join("info").join("exclude");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let missing: Vec<&&str> = patterns
        .iter()
        .filter(|p| !text.lines().any(|l| l.trim() == **p))
        .collect();
    if missing.is_empty() {
        return;
    }
    let mut new = text;
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str("# FoxLayers agent files\n");
    for p in missing {
        new.push_str(p);
        new.push('\n');
    }
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&file, new);
}

/// A unique, shell- and mention-safe file name in the staging folder.
fn unique_name(stem: &str, ext: &str) -> String {
    let clean: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    let clean = clean.trim_matches('-');
    let clean = if clean.is_empty() { "image" } else { clean };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let dir = staging_dir();
    let mut n = 0;
    loop {
        let name = if n == 0 {
            format!("{clean}-{stamp}.{ext}")
        } else {
            format!("{clean}-{stamp}-{n}.{ext}")
        };
        if !dir.join(&name).exists() {
            return name;
        }
        n += 1;
    }
}

/// Save a pasted image (PNG) to the staging folder. Returns the mention path.
pub fn stage_image(img: &eframe::egui::ColorImage) -> Result<String, String> {
    let dir = staging_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = unique_name("pasted", "png");
    write_png(&dir.join(&name), img)?;
    Ok(format!("{DIR}/{name}"))
}

/// Copy a dropped / captured image file to the staging folder. Returns the mention path.
pub fn stage_file(path: &Path) -> Result<String, String> {
    if !is_image(path) {
        return Err(format!("{} isn't an image", path.display()));
    }
    let dir = staging_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "png".into());
    let name = unique_name(&stem, &ext);
    std::fs::copy(path, dir.join(&name)).map_err(|e| format!("Could not copy the image: {e}"))?;
    Ok(format!("{DIR}/{name}"))
}

/// A PNG made in FoxLayers (a picture of the Preview page) → the staging folder; returns its
/// mention path.
pub fn stage_png(bytes: &[u8], stem: &str) -> Result<String, String> {
    let dir = staging_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = unique_name(stem, "png");
    std::fs::write(dir.join(&name), bytes)
        .map_err(|e| format!("Could not save the picture: {e}"))?;
    Ok(format!("{DIR}/{name}"))
}

fn write_png(path: &Path, img: &eframe::egui::ColorImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let [w, h] = img.size;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = img
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    writer.write_image_data(&data).map_err(|e| e.to_string())
}

/// Delete staged files older than 30 days (they're copied into worktrees when used).
pub fn prune_staging() {
    let Ok(rd) = std::fs::read_dir(staging_dir()) else {
        return;
    };
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 3600);
    for e in rd.flatten() {
        if e.metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < old)
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---------------------------------------------------------------------------
// UI: paste, drop, screenshot, chips
// ---------------------------------------------------------------------------

use eframe::egui;
use egui::RichText;
use std::sync::{Arc, Mutex};

/// Put a mention at the end of a message.
pub fn add_mention(text: &mut String, path: &str) {
    if !text.is_empty() && !text.ends_with([' ', '\n']) {
        text.push(' ');
    }
    text.push_str(&crate::prompts::mention(path));
    text.push(' ');
}

/// Take a mention out of a message (and one space after it).
pub fn remove_mention(text: &mut String, path: &str) {
    let m = crate::prompts::mention(path);
    if let Some(i) = text.find(&m) {
        let mut end = i + m.len();
        if text[end..].starts_with(' ') {
            end += 1;
        }
        text.replace_range(i..end, "");
    }
}

/// A small RGBA copy of a PNG for the chips (nearest neighbour, at most `max` px tall).
pub fn thumbnail(path: &Path, max: usize) -> Option<egui::ColorImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let ch = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None, // expanded above
    };
    let scale = (h as f32 / max as f32)
        .max(w as f32 / (max as f32 * 2.0))
        .max(1.0);
    let (tw, th) = (((w as f32) / scale) as usize, ((h as f32) / scale) as usize);
    let (tw, th) = (tw.max(1), th.max(1));
    let mut px = Vec::with_capacity(tw * th);
    for y in 0..th {
        for x in 0..tw {
            let sx = ((x as f32 * scale) as usize).min(w - 1);
            let sy = ((y as f32 * scale) as usize).min(h - 1);
            let i = (sy * w + sx) * ch;
            let p = &buf[i..i + ch];
            px.push(match ch {
                4 => egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]),
                3 => egui::Color32::from_rgb(p[0], p[1], p[2]),
                2 => egui::Color32::from_rgba_unmultiplied(p[0], p[0], p[0], p[1]),
                _ => egui::Color32::from_gray(p[0]),
            });
        }
    }
    Some(egui::ColorImage::new([tw, th], px))
}

/// The file behind a mention: the worktree's copy, else the staged one.
pub fn file_of(rel: &str, worktree: Option<&Path>) -> Option<PathBuf> {
    if let Some(wt) = worktree {
        let p = wt.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    let p = staging_dir().join(Path::new(rel).file_name()?);
    p.is_file().then_some(p)
}

fn texture(ctx: &egui::Context, path: &Path, max: usize) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique(("foxgit_thumb", path, max));
    if let Some(t) = ctx.data(|d| d.get_temp::<Option<egui::TextureHandle>>(id)) {
        return t;
    }
    let tex = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        .then(|| thumbnail(path, max))
        .flatten()
        .map(|img| ctx.load_texture(format!("thumb-{}", path.display()), img, Default::default()));
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

type Shot = Arc<Mutex<Option<Result<PathBuf, String>>>>;

/// Images pasted with ⌘V (with no text on the clipboard) or dropped on the window go into
/// `text` as mentions (folders still open as repositories). Returns an error to show.
pub fn take_images(ctx: &egui::Context, text: &mut String) -> Option<String> {
    let mut err = None;
    let pasted: Vec<Arc<egui::ColorImage>> = ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::PasteImage(img) => Some(img.clone()),
                _ => None,
            })
            .collect()
    });
    for img in pasted {
        match stage_image(&img) {
            Ok(m) => add_mention(text, &m),
            Err(e) => err = Some(format!("Could not save the pasted image: {e}")),
        }
    }
    let dropped: Vec<PathBuf> = ctx.input_mut(|i| {
        let (imgs, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut i.raw.dropped_files)
            .into_iter()
            .partition(|f| is_image(f.path()));
        i.raw.dropped_files = rest;
        imgs.into_iter().map(|f| f.path().to_path_buf()).collect()
    });
    for p in dropped {
        match stage_file(&p) {
            Ok(m) => add_mention(text, &m),
            Err(e) => err = Some(e),
        }
    }
    err
}

/// Image files are being dragged over the window.
pub fn hovering_images(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.raw
            .hovered_files
            .iter()
            .any(|f| f.path.as_deref().is_some_and(is_image))
    })
}

/// A screenshot started with [`start_shot`] under `id` is still being taken.
pub fn shot_busy(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<Shot>(id)).is_some()
}

/// Take a screenshot of an area of the screen (macOS `screencapture -i`); [`poll_shot`] adds it.
pub fn start_shot(ctx: &egui::Context, id: egui::Id) {
    let s: Shot = Arc::new(Mutex::new(None));
    ctx.data_mut(|d| d.insert_temp(id, s.clone()));
    let ctx2 = ctx.clone();
    std::thread::spawn(move || {
        let path = std::env::temp_dir().join(format!("foxgit-shot-{}.png", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let r = std::process::Command::new("screencapture")
            .arg("-i")
            .arg(&path)
            .status();
        let res = match r {
            // Esc in screencapture leaves no file: nothing to say
            Ok(_) if path.is_file() => Ok(path),
            Ok(_) => Err(String::new()),
            Err(e) => Err(format!("Could not start screencapture: {e}")),
        };
        if let Ok(mut g) = s.lock() {
            *g = Some(res);
        }
        ctx2.request_repaint();
    });
}

/// A finished screenshot goes into `text`. Returns an error to show.
pub fn poll_shot(ctx: &egui::Context, id: egui::Id, text: &mut String) -> Option<String> {
    let shot: Shot = ctx.data(|d| d.get_temp::<Shot>(id))?;
    let done = shot.lock().ok().and_then(|mut g| g.take());
    let mut err = None;
    match done {
        Some(Ok(path)) => {
            match stage_file(&path) {
                Ok(m) => add_mention(text, &m),
                Err(e) => err = Some(e),
            }
            let _ = std::fs::remove_file(&path);
            ctx.data_mut(|d| d.remove::<Shot>(id));
        }
        Some(Err(e)) => {
            if !e.is_empty() {
                err = Some(e);
            }
            ctx.data_mut(|d| d.remove::<Shot>(id));
        }
        None => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
    }
    err
}

/// The attached images of `text` as chips (thumbnail, name, ✕).
pub fn image_chips(ui: &mut egui::Ui, text: &mut String, worktree: Option<&Path>) {
    image_chips_with(ui, text, worktree, false);
}

/// [`image_chips`]; with `markup` each chip has a ✏ (its picture is clickable too). Returns the
/// attachment whose markup was asked for.
pub fn image_chips_with(
    ui: &mut egui::Ui,
    text: &mut String,
    worktree: Option<&Path>,
    markup: bool,
) -> Option<String> {
    let ctx = ui.ctx().clone();
    let p = crate::theme::pal(ui);
    let mut remove = None;
    let mut edit = None;
    for rel in &mentions(text) {
        let file = file_of(rel, worktree);
        let name = Path::new(rel)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        egui::Frame::new()
            .fill(p.surface0)
            .stroke(egui::Stroke::new(
                1.0,
                if file.is_some() { p.border } else { p.red },
            ))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(4, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    match file.as_deref().and_then(|f| texture(&ctx, f, 28)) {
                        Some(tex) => {
                            let size = tex.size_vec2();
                            let sense = if markup {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let r =
                                ui.add(egui::Image::new(&tex).fit_to_exact_size(size).sense(sense));
                            if markup && r.clicked() {
                                edit = Some(rel.clone());
                            }
                            if let Some(f) = &file {
                                let big = texture(&ctx, f, 240);
                                r.on_hover_ui(|ui| {
                                    if let Some(b) = big {
                                        ui.add(
                                            egui::Image::new(&b).fit_to_exact_size(b.size_vec2()),
                                        );
                                    }
                                });
                            }
                        }
                        None => {
                            ui.label(RichText::new("🖼").color(p.subtext));
                        }
                    }
                    ui.label(RichText::new(short_name(&name)).small().color(p.subtext))
                        .on_hover_text(if file.is_some() {
                            name.clone()
                        } else {
                            format!("{name} — the file is gone")
                        });
                    if markup
                        && file.is_some()
                        && ui
                            .small_button("✏")
                            .on_hover_text("Mark up — boxes, arrows and numbered notes on it")
                            .clicked()
                    {
                        edit = Some(rel.clone());
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text("Remove from the message")
                        .clicked()
                    {
                        remove = Some(rel.clone());
                    }
                });
            });
    }
    if let Some(r) = remove {
        remove_mention(text, &r);
    }
    edit
}

/// Under a message box: the attached images as chips (thumbnail, ✕), 📷 Screenshot on macOS,
/// and — when `take_input` — images pasted with ⌘V or dropped on the window are added to
/// `text`. Returns an error to show, if any.
pub fn strip(
    ui: &mut egui::Ui,
    text: &mut String,
    worktree: Option<&Path>,
    take_input: bool,
) -> Option<String> {
    let mut err = None;
    let ctx = ui.ctx().clone();
    if take_input {
        err = take_images(&ctx, text);
    }
    let shot_id = ui.scope_id().with("foxgit_shot");
    if let Some(e) = poll_shot(&ctx, shot_id, text) {
        err = Some(e);
    }
    let p = crate::theme::pal(ui);
    let attached = mentions(text);
    let hovering = take_input && hovering_images(&ctx);
    if attached.is_empty() && !hovering && !cfg!(target_os = "macos") {
        return err;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        image_chips(ui, text, worktree);
        if cfg!(target_os = "macos") && take_input {
            let busy = shot_busy(&ctx, shot_id);
            if ui
                .add_enabled(!busy, egui::Button::new(RichText::new(if busy { "📷 Select an area…" } else { "📷 Screenshot" }).small()))
                .on_hover_text("Take a screenshot of an area of the screen and attach it (⌘V pastes an image too, or drop image files here)")
                .clicked()
            {
                start_shot(&ctx, shot_id);
            }
        }
        if hovering {
            ui.label(RichText::new("Drop to attach the image(s)").small().strong().color(p.accent_hover));
        }
    });
    err
}

fn short_name(name: &str) -> String {
    if name.chars().count() > 22 {
        let tail: String = name
            .chars()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{}…{tail}", name.chars().take(12).collect::<String>())
    } else {
        name.to_string()
    }
}

/// Thumbnails of the images a sent message mentions (chat history).
pub fn thumbs(ui: &mut egui::Ui, text: &str) {
    let list = mentions(text);
    if list.is_empty() {
        return;
    }
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        for rel in list {
            let Some(f) = file_of(&rel, None) else {
                continue;
            };
            if let Some(tex) = texture(&ctx, &f, 72) {
                let r = ui.add(
                    egui::Image::new(&tex)
                        .fit_to_exact_size(tex.size_vec2())
                        .corner_radius(4.0),
                );
                let big = texture(&ctx, &f, 360);
                r.on_hover_ui(|ui| {
                    if let Some(b) = big {
                        ui.add(egui::Image::new(&b).fit_to_exact_size(b.size_vec2()));
                    }
                });
            }
        }
    });
}

/// Dev only: a made-up screenshot (a little window mock-up) for `FOXGIT_DEMO=images`.
#[cfg(debug_assertions)]
pub(super) fn demo_image() -> Option<String> {
    let (w, h) = (320usize, 200usize);
    let mut px = vec![egui::Color32::from_rgb(30, 32, 44); w * h];
    for y in 0..h {
        for x in 0..w {
            let c = if y < 22 {
                egui::Color32::from_rgb(52, 56, 74) // title bar
            } else if (40..60).contains(&y) && (20..300).contains(&x) {
                egui::Color32::from_rgb(220, 80, 90) // the error banner
            } else if y > 80 && y % 18 < 8 && (20..(60 + (y * 7) % 220)).contains(&x) {
                egui::Color32::from_rgb(120, 130, 160) // text lines
            } else {
                continue;
            };
            px[y * w + x] = c;
        }
    }
    stage_image(&egui::ColorImage::new([w, h], px)).ok()
}

#[cfg(debug_assertions)]
impl super::Agents {
    /// Dev only (`FOXGIT_DEMO=images[:new]`): an image in a chat's message box and history,
    /// or in the New chat dialog.
    pub fn demo_images(&mut self, id: Option<u64>) {
        let Some(m) = demo_image() else { return };
        if let Some(f) = self.new_task.as_mut() {
            f.prompt = "The checkout page breaks on mobile — see the screenshot.".into();
            add_mention(&mut f.prompt, &m);
            return;
        }
        if let Some(t) = id.and_then(|id| self.tasks.iter_mut().find(|t| t.id == id)) {
            let mut sent = "Here's what the error looks like:".to_string();
            add_mention(&mut sent, &m);
            t.push(super::Role::You, sent);
            t.push(super::Role::Agent, "I see the red banner: the request fails before the form loads. Looking at `src/checkout.rs` now.".into());
            t.input = "And this one after my fix:".into();
            if let Some(m2) = demo_image() {
                add_mention(&mut t.input, &m2);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_editing_and_thumbnails() {
        let mut t = String::from("look");
        add_mention(&mut t, ".foxgit/attachments/a.png");
        add_mention(&mut t, ".foxgit/attachments/b.png");
        assert_eq!(
            t,
            "look @.foxgit/attachments/a.png @.foxgit/attachments/b.png "
        );
        remove_mention(&mut t, ".foxgit/attachments/a.png");
        assert_eq!(t, "look @.foxgit/attachments/b.png ");
        // a 300×100 image → at most 28 px tall, twice as wide at most
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.png");
        write_png(
            &f,
            &egui::ColorImage::new([300, 100], vec![egui::Color32::BLUE; 30_000]),
        )
        .unwrap();
        let th = thumbnail(&f, 28).unwrap();
        assert!(th.size[1] <= 28 && th.size[0] <= 56, "{:?}", th.size);
        assert_eq!(th.pixels[0], egui::Color32::BLUE);
        assert_eq!(
            short_name("pasted-20261208-142000.png"),
            "pasted-20261…2000.png"
        );
    }

    #[test]
    fn mentions_are_found_once() {
        let t = "Look at @.foxgit/attachments/a-1.png, and (@.foxgit/attachments/b.jpg). Again @.foxgit/attachments/a-1.png\n@src/main.rs";
        assert_eq!(
            mentions(t),
            [".foxgit/attachments/a-1.png", ".foxgit/attachments/b.jpg"]
        );
        assert!(mentions("@.foxgit/attachments/ nothing").is_empty());
    }

    #[test]
    fn staged_images_go_into_the_worktree_and_stay_out_of_git() {
        let repo = tempfile::tempdir().unwrap();
        let r = repo.path();
        let out = crate::git::run_git(r, &["init".into(), "-q".into()], None);
        assert!(out.ok, "{}", out.text);
        // a pasted 2×1 image
        let img = eframe::egui::ColorImage::new([2, 1], vec![eframe::egui::Color32::RED; 2]);
        let m = stage_image(&img).unwrap();
        assert!(m.starts_with(".foxgit/attachments/pasted-") && m.ends_with(".png"));
        let prompt = format!("What's wrong here? @{m}");
        assert_eq!(prepare(r, &prompt, &[".aider*"]), 1);
        let copied = r.join(&m);
        assert!(copied.is_file());
        assert_eq!(images_in(&prompt, r), vec![copied.clone()]);
        // decodes as a PNG of the right size
        let dec = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&copied).unwrap(),
        ));
        let reader = dec.read_info().unwrap();
        assert_eq!((reader.info().width, reader.info().height), (2, 1));
        // ignored by git (not shown as a change), Aider's files too
        let st = crate::git::run_git(
            r,
            &[
                "status".into(),
                "--porcelain".into(),
                "--untracked-files=all".into(),
            ],
            None,
        );
        assert!(!st.text.contains(".foxgit"), "{}", st.text);
        let ex = std::fs::read_to_string(r.join(".git/info/exclude")).unwrap();
        assert!(ex.contains(".foxgit/") && ex.contains(".aider*"));
        // once only
        prepare(r, &prompt, &[".aider*"]);
        let ex2 = std::fs::read_to_string(r.join(".git/info/exclude")).unwrap();
        assert_eq!(ex, ex2);
        // dropped files: images only
        assert!(stage_file(&r.join(".git/info/exclude")).is_err());
        let again = stage_file(&copied).unwrap();
        assert_ne!(again, m);
    }
}
