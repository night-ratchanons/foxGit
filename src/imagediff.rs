//! Image diff: png / jpg / gif / webp / bmp / ico changes shown as pictures instead of "Binary
//! file" — Side by side (with dimensions and the file size change), Swipe (a slider uncovers
//! the new version over the old one) and Onion skin (the new version faded over the old one).
//! Added files show only the new picture, deleted ones only the old.
//!
//! Pictures are read (blobs through libgit2, working-copy files from disk) and decoded with the
//! `image` crate on a thread, then kept as textures in [`Images`], an app-wide cache keyed by
//! blob id (one picture used by several diffs / previews is decoded once). Files over
//! [`MAX_BYTES`] or [`MAX_SIDE`] pixels a side aren't decoded; big ones are scaled down to the
//! GPU's texture limit for display (the real size is still shown). SVG stays a text diff.

use crate::app::RepoTab;
use crate::git::{ChangeKind, DiffTarget, FileDiff};
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Sense, Stroke, Vec2};
use git2::Oid;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Larger files aren't decoded.
pub const MAX_BYTES: u64 = 50 << 20;
/// Larger pictures (either side, in pixels) aren't decoded.
pub const MAX_SIDE: u32 = 8192;
/// Textures are at most this big (scaled down on the thread).
const TEX_SIDE: u32 = 4096;
/// Pictures kept as textures …
const CACHE: usize = 24;
/// … and the GPU memory they may take together (the newest one is always kept).
const CACHE_BYTES: usize = 384 << 20;

// ---------------------------------------------------------------------------
// Formats, sizes, layout math (pure)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Ico,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Gif => "GIF",
            Format::WebP => "WebP",
            Format::Bmp => "BMP",
            Format::Ico => "ICO",
        }
    }

    fn image_format(self) -> image::ImageFormat {
        match self {
            Format::Png => image::ImageFormat::Png,
            Format::Jpeg => image::ImageFormat::Jpeg,
            Format::Gif => image::ImageFormat::Gif,
            Format::WebP => image::ImageFormat::WebP,
            Format::Bmp => image::ImageFormat::Bmp,
            Format::Ico => image::ImageFormat::Ico,
        }
    }

    /// By file extension (case-insensitive). SVG isn't one: it's text.
    pub fn from_path(path: &str) -> Option<Format> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let (_, ext) = name.rsplit_once('.')?;
        Some(match ext.to_ascii_lowercase().as_str() {
            "png" => Format::Png,
            "jpg" | "jpeg" => Format::Jpeg,
            "gif" => Format::Gif,
            "webp" => Format::WebP,
            "bmp" => Format::Bmp,
            "ico" => Format::Ico,
            _ => return None,
        })
    }

    /// By the first bytes of the file.
    pub fn sniff(b: &[u8]) -> Option<Format> {
        if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Format::Png)
        } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Format::Jpeg)
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            Some(Format::Gif)
        } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
            Some(Format::WebP)
        } else if b.starts_with(b"BM") && b.len() >= 14 {
            Some(Format::Bmp)
        } else if b.starts_with(&[0, 0, 1, 0]) && b.len() >= 6 {
            Some(Format::Ico)
        } else {
            None
        }
    }
}

/// A path the image diff / preview shows as a picture.
pub fn is_image(path: &str) -> bool {
    Format::from_path(path).is_some()
}

/// "820 B", "12.3 KB", "4.1 MB".
pub fn human_size(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / K / K)
    } else {
        format!("{:.1} GB", f / K / K / K)
    }
}

/// "+2.6 KB (+21%)", "−1.0 KB (−8%)", "same size".
pub fn size_delta(old: u64, new: u64) -> String {
    if old == new {
        return "same size".into();
    }
    let (sign, d) = if new > old {
        ("+", new - old)
    } else {
        ("−", old - new)
    };
    if old == 0 {
        return format!("{sign}{}", human_size(d));
    }
    let pct = (d as f64 / old as f64 * 100.0).round();
    format!("{sign}{} ({sign}{pct}%)", human_size(d))
}

/// Scale that fits `img` into `avail` (never more than `max_scale`).
pub fn fit(img: Vec2, avail: Vec2, max_scale: f32) -> f32 {
    if img.x <= 0.0 || img.y <= 0.0 || avail.x <= 0.0 || avail.y <= 0.0 {
        return 0.0;
    }
    (avail.x / img.x).min(avail.y / img.y).min(max_scale)
}

/// How far small pictures (icons) may be blown up: up to 4×, until ~128 points.
pub fn max_zoom(img: Vec2) -> f32 {
    (128.0 / img.x.max(img.y).max(1.0)).clamp(1.0, 4.0)
}

/// X of the swipe divider for slider value `t` (0 = all old … 1 = all new).
pub fn swipe_x(rect: Rect, t: f32) -> f32 {
    rect.left() + rect.width() * t.clamp(0.0, 1.0)
}

/// Slider value for a pointer at `x` over `rect`.
pub fn swipe_t(rect: Rect, x: f32) -> f32 {
    if rect.width() <= 0.0 {
        return 0.5;
    }
    ((x - rect.left()) / rect.width()).clamp(0.0, 1.0)
}

/// Tint that draws the new picture at opacity `t` over the old one (onion skin).
pub fn onion_tint(t: f32) -> Color32 {
    let a = (t.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_white_alpha(a)
}

/// `size` (w, h) centred in `outer`.
fn centered(outer: Rect, size: Vec2) -> Rect {
    Rect::from_center_size(outer.center(), size)
}

// ---------------------------------------------------------------------------
// Loading + cache
// ---------------------------------------------------------------------------

/// Where a picture comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A blob of the repository at this path.
    Blob(PathBuf, Oid),
    /// A file on disk, with its length and modification time (a change reloads it).
    File(PathBuf, u64, u128),
}

impl Source {
    /// A working-copy file as it is now (None when it's gone).
    pub fn file(path: &Path) -> Option<Source> {
        let md = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Some(Source::File(path.to_path_buf(), md.len(), mtime))
    }
}

/// A decoded picture, ready to become a texture.
pub struct Decoded {
    /// Real size in pixels (the texture may be smaller).
    pub size: [u32; 2],
    pub bytes: u64,
    pub format: Option<Format>,
    pub image: egui::ColorImage,
}

/// Decode `bytes`; `max_tex` = largest texture side the GPU takes.
pub fn decode(bytes: &[u8], max_tex: u32) -> Result<Decoded, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "Too large to show ({}, the limit is {})",
            human_size(bytes.len() as u64),
            human_size(MAX_BYTES)
        ));
    }
    let format = Format::sniff(bytes);
    let cursor = std::io::Cursor::new(bytes);
    let mut reader = match format {
        Some(f) => image::ImageReader::with_format(cursor, f.image_format()),
        None => image::ImageReader::new(cursor)
            .with_guessed_format()
            .map_err(|e| e.to_string())?,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => {
            format!("Too large to show (more than {MAX_SIDE} pixels a side)")
        }
        image::ImageError::Unsupported(_) => "Not a picture FoxLayers can show".to_string(),
        e => format!("Can't read this picture: {e}"),
    })?;
    let size = [img.width(), img.height()];
    let side = max_tex.clamp(256, TEX_SIDE);
    let img = if size[0] > side || size[1] > side {
        img.thumbnail(side, side)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Ok(Decoded {
        size,
        bytes: bytes.len() as u64,
        format,
        image,
    })
}

/// Read and decode a picture (on a thread). Returns its blob id too.
fn load(src: &Source, max_tex: u32) -> Result<(Oid, Decoded), String> {
    let bytes = match src {
        Source::Blob(repo, oid) => {
            let repo = crate::git::Repo::open(repo)?;
            let blob = repo.repo.find_blob(*oid).map_err(|e| e.to_string())?;
            if blob.size() as u64 > MAX_BYTES {
                return Err(format!(
                    "Too large to show ({}, the limit is {})",
                    human_size(blob.size() as u64),
                    human_size(MAX_BYTES)
                ));
            }
            blob.content().to_vec()
        }
        Source::File(path, len, _) => {
            if *len > MAX_BYTES {
                return Err(format!(
                    "Too large to show ({}, the limit is {})",
                    human_size(*len),
                    human_size(MAX_BYTES)
                ));
            }
            std::fs::read(path).map_err(|e| e.to_string())?
        }
    };
    let oid = match src {
        Source::Blob(_, oid) => *oid,
        Source::File(..) => {
            Oid::hash_object(git2::ObjectType::Blob, &bytes).map_err(|e| e.to_string())?
        }
    };
    decode(&bytes, max_tex).map(|d| (oid, d))
}

/// A picture on the GPU.
#[derive(Clone)]
pub struct Pic {
    pub tex: egui::TextureHandle,
    /// Real size in pixels.
    pub size: [u32; 2],
    pub bytes: u64,
    pub format: Option<Format>,
}

impl Pic {
    pub fn size_vec(&self) -> Vec2 {
        vec2(self.size[0] as f32, self.size[1] as f32)
    }

    /// "320 × 200 · PNG · 12.3 KB"
    pub fn info(&self) -> String {
        let mut s = format!("{} × {}", self.size[0], self.size[1]);
        if let Some(f) = self.format {
            s.push_str(&format!(" · {}", f.name()));
        }
        s.push_str(&format!(" · {}", human_size(self.bytes)));
        s
    }
}

/// State of one picture.
pub enum Got {
    Loading,
    Ready(Pic),
    Failed(String),
}

type Done = (Source, Result<(Oid, Decoded), String>);

/// App-wide cache of decoded pictures (see the module docs).
pub struct Images {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    pending: HashSet<Source>,
    resolved: HashMap<Source, Result<Oid, String>>,
    pics: HashMap<Oid, Pic>,
    /// Oldest first: (blob id, texture bytes).
    order: VecDeque<(Oid, usize)>,
}

impl Default for Images {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            pending: HashSet::new(),
            resolved: HashMap::new(),
            pics: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

/// The shared cache (lives in egui's memory).
pub fn images(ctx: &egui::Context) -> Arc<Mutex<Images>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Images>>>(egui::Id::unique("foxgit_images"))
            .clone()
    })
}

impl Images {
    /// The picture of `src`, starting to load it when needed.
    pub fn get(&mut self, ctx: &egui::Context, src: &Source) -> Got {
        self.poll(ctx);
        if let Source::Blob(_, oid) = src {
            if let Some(p) = self.pics.get(oid) {
                return Got::Ready(p.clone());
            }
        }
        match self.resolved.get(src) {
            Some(Ok(oid)) => {
                if let Some(p) = self.pics.get(oid) {
                    return Got::Ready(p.clone());
                }
                // evicted: load again
                self.resolved.remove(src);
            }
            Some(Err(e)) => return Got::Failed(e.clone()),
            None => {}
        }
        if self.pending.insert(src.clone()) {
            let (tx, src2, ctx2) = (self.tx.clone(), src.clone(), ctx.clone());
            let max_tex = ctx.input(|i| i.max_texture_side) as u32;
            std::thread::spawn(move || {
                let res = load(&src2, max_tex);
                let _ = tx.send((src2, res));
                ctx2.request_repaint();
            });
        }
        Got::Loading
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((src, res)) = self.rx.try_recv() {
            self.pending.remove(&src);
            match res {
                Ok((oid, d)) => {
                    if let std::collections::hash_map::Entry::Vacant(slot) = self.pics.entry(oid) {
                        let opts = egui::TextureOptions {
                            // crisp pixels when icons are blown up
                            magnification: egui::TextureFilter::Nearest,
                            ..egui::TextureOptions::LINEAR
                        };
                        let [w, h] = d.image.size;
                        let tex = ctx.load_texture(format!("image {oid}"), d.image, opts);
                        slot.insert(Pic {
                            tex,
                            size: d.size,
                            bytes: d.bytes,
                            format: d.format,
                        });
                        self.order.push_back((oid, w * h * 4));
                        while self.order.len() > 1
                            && (self.order.len() > CACHE
                                || self.order.iter().map(|o| o.1).sum::<usize>() > CACHE_BYTES)
                        {
                            if let Some((old, _)) = self.order.pop_front() {
                                self.pics.remove(&old);
                            }
                        }
                    }
                    self.resolved.insert(src, Ok(oid));
                }
                Err(e) => {
                    self.resolved.insert(src, Err(e));
                }
            }
        }
        // stale file entries (older versions of a file) don't pile up
        if self.resolved.len() > CACHE * 4 {
            let pics = &self.pics;
            self.resolved
                .retain(|_, r| r.as_ref().is_ok_and(|o| pics.contains_key(o)));
        }
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    SideBySide,
    Swipe,
    Onion,
}

#[derive(Clone, Copy)]
struct View {
    mode: Mode,
    swipe: f32,
    onion: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            mode: Mode::SideBySide,
            swipe: 0.5,
            onion: 0.5,
        }
    }
}

fn view_id() -> egui::Id {
    egui::Id::unique("image_diff_view")
}

/// The two sides of the shown diff: (old, new); None = that side has no file.
fn sources(tab: &RepoTab, diff: &FileDiff) -> (Option<Source>, Option<Source>) {
    let added = matches!(diff.delta, Some(ChangeKind::Added | ChangeKind::Untracked));
    let deleted = diff.delta == Some(ChangeKind::Deleted);
    let blob = |o: Option<Oid>| o.map(|o| Source::Blob(tab.path.clone(), o));
    let old = if added { None } else { blob(diff.oids.0) };
    let new = if deleted {
        None
    } else {
        match &tab.diff_target {
            Some(DiffTarget::Unstaged { path }) => Source::file(&tab.path.join(path)),
            _ => blob(diff.oids.1),
        }
    };
    (old, new)
}

/// The image diff for the shown file; false when it isn't a picture (the text diff shows).
pub fn show(ui: &mut egui::Ui, tab: &RepoTab, diff: &FileDiff) -> bool {
    let path = match &tab.diff_target {
        Some(
            DiffTarget::Commit { path, .. }
            | DiffTarget::Staged { path }
            | DiffTarget::Unstaged { path },
        ) => path,
        None => return false,
    };
    // an LFS pointer or a mis-named text file stays a text diff
    if !diff.binary || !is_image(path) {
        return false;
    }
    let (old_src, new_src) = sources(tab, diff);
    let cache = images(ui.ctx());
    let (old, new) = {
        let mut im = cache.lock().unwrap_or_else(|e| e.into_inner());
        (
            old_src.as_ref().map(|s| im.get(ui.ctx(), s)),
            new_src.as_ref().map(|s| im.get(ui.ctx(), s)),
        )
    };
    let mut v: View = ui.data(|d| d.get_temp(view_id())).unwrap_or_default();
    pictures(ui, old.as_ref(), new.as_ref(), &mut v);
    ui.data_mut(|d| d.insert_temp(view_id(), v));
    true
}

fn pictures(ui: &mut egui::Ui, old: Option<&Got>, new: Option<&Got>, v: &mut View) {
    let p = pal(ui);
    let both = match (old, new) {
        (Some(Got::Ready(a)), Some(Got::Ready(b))) => Some((a, b)),
        _ => None,
    };
    // ---- bar: modes + what changed (one picture: its caption says it all)
    if let Some((a, b)) = both {
        ui.horizontal(|ui| {
            let mut i = v.mode as usize;
            if theme::segmented(ui, &["Side by side", "Swipe", "Onion skin"], &mut i) {
                v.mode = [Mode::SideBySide, Mode::Swipe, Mode::Onion][i];
            }
            ui.add_space(8.0);
            let dims = if a.size == b.size {
                format!("{} × {}", b.size[0], b.size[1])
            } else {
                format!(
                    "{} × {}  →  {} × {}",
                    a.size[0], a.size[1], b.size[0], b.size[1]
                )
            };
            let text = format!(
                "{dims}  ·  {}  →  {}  ({})",
                human_size(a.bytes),
                human_size(b.bytes),
                size_delta(a.bytes, b.bytes)
            );
            ui.add(egui::Label::new(RichText::new(text).color(p.subtext)).truncate());
        });
        ui.add_space(6.0);
    }

    let avail = ui.available_rect_before_wrap();
    ui.allocate_rect(avail, Sense::hover());
    if let Some((a, b)) = both {
        match v.mode {
            Mode::SideBySide => side_by_side(ui, avail, a, b),
            Mode::Swipe => swipe(ui, avail, a, b, v),
            Mode::Onion => onion(ui, avail, a, b, v),
        }
        return;
    }
    // one side only, or still loading / failed
    match (old, new) {
        (None, Some(g)) => single(ui, avail, g, "Added", None),
        (Some(g), None) => single(ui, avail, g, "Deleted", None),
        (Some(a), Some(b)) => {
            let w = (avail.width() - 12.0) / 2.0;
            let l = Rect::from_min_size(avail.min, vec2(w, avail.height()));
            let r = Rect::from_min_size(pos2(l.right() + 12.0, avail.top()), l.size());
            single(ui, l, a, "Before", None);
            single(ui, r, b, "After", None);
        }
        (None, None) => {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Nothing to show").weak());
            });
        }
    }
}

/// Checkerboard behind transparent pictures.
fn checker(ui: &egui::Ui, rect: Rect) {
    let p = pal(ui);
    let (a, b) = if p.dark {
        (Color32::from_gray(44), Color32::from_gray(58))
    } else {
        (Color32::from_gray(236), Color32::from_gray(250))
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 0.0, a);
    let cell = 8.0;
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    // very large boxes: plain background (too many squares to paint each frame)
    if cols * rows > 40_000 {
        return;
    }
    for y in 0..rows {
        for x in (y % 2..cols).step_by(2) {
            let r = Rect::from_min_size(
                pos2(rect.left() + x as f32 * cell, rect.top() + y as f32 * cell),
                vec2(cell, cell),
            )
            .intersect(rect);
            painter.rect_filled(r, 0.0, b);
        }
    }
}

const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// Label pill in the top-left corner of `rect`.
fn corner_label(ui: &egui::Ui, rect: Rect, text: &str) {
    let p = pal(ui);
    let painter = ui.painter();
    let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(11.5), p.text_strong);
    let r = Rect::from_min_size(rect.left_top() + vec2(6.0, 6.0), g.size() + vec2(12.0, 6.0));
    painter.rect_filled(r, 6.0, theme::alpha(p.crust, 0.85));
    painter.galley(r.min + vec2(6.0, 3.0), g, p.text_strong);
}

/// One picture (or its loading / error state) fitted into `area` with a caption above.
fn single(ui: &mut egui::Ui, area: Rect, g: &Got, caption: &str, scale: Option<f32>) {
    let p = pal(ui);
    let cap_h = 22.0;
    let caption_text = match g {
        Got::Ready(pic) => format!("{caption}  ·  {}", pic.info()),
        _ => caption.to_string(),
    };
    ui.painter().text(
        pos2(area.left() + 2.0, area.top() + cap_h / 2.0),
        egui::Align2::LEFT_CENTER,
        caption_text,
        FontId::proportional(12.5),
        p.subtext,
    );
    let body = Rect::from_min_max(pos2(area.left(), area.top() + cap_h), area.max);
    match g {
        Got::Ready(pic) => {
            let s = pic.size_vec();
            let scale = scale.unwrap_or_else(|| fit(s, body.size() - vec2(8.0, 8.0), max_zoom(s)));
            let r = Rect::from_min_size(
                pos2(body.center().x - s.x * scale / 2.0, body.top() + 4.0),
                s * scale,
            );
            checker(ui, r);
            ui.painter().image(pic.tex.id(), r, FULL_UV, Color32::WHITE);
            ui.painter().rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Outside,
            );
        }
        Got::Loading => {
            let c = body.center();
            ui.place(
                Rect::from_center_size(c, vec2(24.0, 24.0)),
                egui::Spinner::new().size(18.0),
            );
        }
        Got::Failed(e) => {
            ui.painter().text(
                body.center(),
                egui::Align2::CENTER_CENTER,
                e,
                FontId::proportional(13.0),
                p.red,
            );
        }
    }
}

/// Both pictures at the same scale, so a change of size shows.
fn side_by_side(ui: &mut egui::Ui, avail: Rect, a: &Pic, b: &Pic) {
    let w = (avail.width() - 12.0) / 2.0;
    let l = Rect::from_min_size(avail.min, vec2(w, avail.height()));
    let r = Rect::from_min_size(pos2(l.right() + 12.0, avail.top()), l.size());
    let body = vec2(w, avail.height() - 22.0) - vec2(8.0, 8.0);
    let (sa, sb) = (a.size_vec(), b.size_vec());
    let zoom = max_zoom(vec2(sa.x.max(sb.x), sa.y.max(sb.y)));
    let scale = fit(sa, body, zoom).min(fit(sb, body, zoom));
    single(ui, l, &Got::Ready(a.clone()), "Before", Some(scale));
    single(ui, r, &Got::Ready(b.clone()), "After", Some(scale));
}

/// Box both pictures share (swipe / onion), and each picture's rect inside it.
fn shared_layout(avail: Rect, a: &Pic, b: &Pic) -> (Rect, Rect, Rect) {
    let (sa, sb) = (a.size_vec(), b.size_vec());
    let size = vec2(sa.x.max(sb.x), sa.y.max(sb.y));
    let scale = fit(size, avail.size() - vec2(8.0, 8.0), max_zoom(size));
    let outer = Rect::from_min_size(
        pos2(avail.center().x - size.x * scale / 2.0, avail.top() + 4.0),
        size * scale,
    );
    (
        outer,
        centered(outer, sa * scale),
        centered(outer, sb * scale),
    )
}

fn swipe(ui: &mut egui::Ui, avail: Rect, a: &Pic, b: &Pic, v: &mut View) {
    let p = pal(ui);
    let slider_h = 32.0;
    let area = Rect::from_min_max(avail.min, pos2(avail.right(), avail.bottom() - slider_h));
    let (outer, ra, rb) = shared_layout(area, a, b);
    let resp = ui.interact(outer, ui.scope_id().with("swipe"), Sense::click_and_drag());
    if let Some(pos) = resp.interact_pointer_pos() {
        v.swipe = swipe_t(outer, pos.x);
    }
    let x = swipe_x(outer, v.swipe);
    checker(ui, outer);
    let left = Rect::from_min_max(outer.min, pos2(x, outer.bottom()));
    let right = Rect::from_min_max(pos2(x, outer.top()), outer.max);
    ui.painter()
        .with_clip_rect(left)
        .image(a.tex.id(), ra, FULL_UV, Color32::WHITE);
    ui.painter()
        .with_clip_rect(right)
        .image(b.tex.id(), rb, FULL_UV, Color32::WHITE);
    ui.painter().rect_stroke(
        outer,
        0.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Outside,
    );
    // divider + handle
    ui.painter().line_segment(
        [pos2(x, outer.top()), pos2(x, outer.bottom())],
        Stroke::new(2.0, p.accent),
    );
    ui.painter().circle(
        pos2(x, outer.center().y),
        8.0,
        p.accent,
        Stroke::new(2.0, p.on_accent),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if v.swipe > 0.02 {
        corner_label(ui, left, "Before");
    }
    if v.swipe < 0.98 {
        let lab = Rect::from_min_max(pos2(outer.right() - 70.0, outer.top()), outer.max);
        corner_label(ui, lab.intersect(right), "After");
    }
    slider_row(ui, avail, outer, slider_h, &mut v.swipe, "Before", "After");
}

fn onion(ui: &mut egui::Ui, avail: Rect, a: &Pic, b: &Pic, v: &mut View) {
    let p = pal(ui);
    let slider_h = 32.0;
    let area = Rect::from_min_max(avail.min, pos2(avail.right(), avail.bottom() - slider_h));
    let (outer, ra, rb) = shared_layout(area, a, b);
    checker(ui, outer);
    ui.painter().image(a.tex.id(), ra, FULL_UV, Color32::WHITE);
    ui.painter()
        .image(b.tex.id(), rb, FULL_UV, onion_tint(v.onion));
    ui.painter().rect_stroke(
        outer,
        0.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Outside,
    );
    slider_row(ui, avail, outer, slider_h, &mut v.onion, "Before", "After");
}

/// "Before ——o—— After" right under the picture (`pic`).
fn slider_row(
    ui: &mut egui::Ui,
    avail: Rect,
    pic: Rect,
    h: f32,
    t: &mut f32,
    left: &str,
    right: &str,
) {
    let top = (pic.bottom() + 8.0).min(avail.bottom() - h);
    let row = Rect::from_min_size(pos2(avail.left(), top), vec2(avail.width(), h));
    ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
        ui.horizontal_centered(|ui| {
            let p = pal(ui);
            let w = (row.width() * 0.5).clamp(160.0, 520.0);
            ui.add_space(((row.width() - w) / 2.0 - 60.0).max(0.0));
            ui.label(RichText::new(left).color(p.subtext));
            ui.spacing_mut().slider_width = w;
            ui.add(egui::Slider::new(t, 0.0..=1.0).show_value(false));
            ui.label(RichText::new(right).color(p.subtext));
        });
    });
}

/// Dev only (`FOXGIT_DEMO=imgdiff:side|swipe|onion`): the image diff mode (with `diff:<png>`).
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, k: &str, arg: &str) -> bool {
    if k != "imgdiff" {
        return false;
    }
    let mut v = View::default();
    match arg {
        "swipe" => {
            v.mode = Mode::Swipe;
            v.swipe = 0.42;
        }
        "onion" => {
            v.mode = Mode::Onion;
            v.onion = 0.35;
        }
        _ => {}
    }
    ctx.data_mut(|d| d.insert_temp(view_id(), v));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_extension_and_magic() {
        assert_eq!(Format::from_path("assets/Logo.PNG"), Some(Format::Png));
        assert_eq!(Format::from_path("a/b.jpeg"), Some(Format::Jpeg));
        assert_eq!(Format::from_path("x.jpg"), Some(Format::Jpeg));
        assert_eq!(Format::from_path("favicon.ico"), Some(Format::Ico));
        assert_eq!(Format::from_path("icon.svg"), None, "SVG is text");
        assert_eq!(Format::from_path("png"), None);
        assert_eq!(Format::from_path("dir.png/readme"), None);
        assert!(is_image("ไทย รูป.webp"));

        assert_eq!(Format::sniff(b"\x89PNG\r\n\x1a\n...."), Some(Format::Png));
        assert_eq!(Format::sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some(Format::Jpeg));
        assert_eq!(Format::sniff(b"GIF89a.."), Some(Format::Gif));
        assert_eq!(Format::sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(Format::WebP));
        assert_eq!(
            Format::sniff(b"BM\0\0\0\0\0\0\0\0\0\0\0\0"),
            Some(Format::Bmp)
        );
        assert_eq!(Format::sniff(&[0, 0, 1, 0, 1, 0]), Some(Format::Ico));
        assert_eq!(Format::sniff(b"<svg"), None);
        assert_eq!(Format::sniff(b""), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(820), "820 B");
        assert_eq!(human_size(12_595), "12.3 KB");
        assert_eq!(human_size(4_300_000), "4.1 MB");
        assert_eq!(size_delta(1000, 1000), "same size");
        assert_eq!(size_delta(10_240, 12_800), "+2.5 KB (+25%)");
        assert_eq!(size_delta(12_800, 10_240), "−2.5 KB (−20%)");
        assert_eq!(size_delta(0, 2048), "+2.0 KB");
    }

    #[test]
    fn fitting_swipe_and_onion_math() {
        // a wide picture in a square box: width decides
        assert_eq!(fit(vec2(400.0, 100.0), vec2(200.0, 200.0), 1.0), 0.5);
        // never blown up past the limit
        assert_eq!(fit(vec2(10.0, 10.0), vec2(500.0, 500.0), 4.0), 4.0);
        assert_eq!(fit(vec2(0.0, 10.0), vec2(500.0, 500.0), 1.0), 0.0);
        assert_eq!(max_zoom(vec2(16.0, 16.0)), 4.0);
        assert_eq!(max_zoom(vec2(64.0, 32.0)), 2.0);
        assert_eq!(max_zoom(vec2(800.0, 600.0)), 1.0);

        let r = Rect::from_min_size(pos2(100.0, 0.0), vec2(200.0, 50.0));
        assert_eq!(swipe_x(r, 0.0), 100.0);
        assert_eq!(swipe_x(r, 0.25), 150.0);
        assert_eq!(swipe_x(r, 7.0), 300.0, "clamped");
        assert_eq!(swipe_t(r, 150.0), 0.25);
        assert_eq!(swipe_t(r, 0.0), 0.0);
        assert_eq!(swipe_t(r, 999.0), 1.0);

        assert_eq!(onion_tint(0.0).a(), 0);
        assert_eq!(onion_tint(1.0).a(), 255);
        assert_eq!(onion_tint(0.5).a(), 128);
    }

    #[test]
    fn decodes_png_and_rejects_junk() {
        // a 3×2 PNG made with the png crate
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, 3, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[200u8; 3 * 2 * 4]).unwrap();
        }
        let d = decode(&buf, 4096).unwrap();
        assert_eq!(d.size, [3, 2]);
        assert_eq!(d.format, Some(Format::Png));
        assert_eq!(d.image.size, [3, 2]);
        assert!(decode(b"not a picture at all", 4096).is_err());
        // a broken PNG (right magic, nothing after it)
        assert!(decode(b"\x89PNG\r\n\x1a\n", 4096).is_err());
    }

    #[test]
    fn large_pictures_are_scaled_for_the_gpu() {
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, 600, 300);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&vec![10u8; 600 * 300 * 3]).unwrap();
        }
        let d = decode(&buf, 300).unwrap();
        assert_eq!(d.size, [600, 300], "real size kept");
        assert!(d.image.size[0] <= 300 && d.image.size[1] <= 300);
    }
}
