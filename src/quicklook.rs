//! What an HTML page, an SVG or a PDF looks like, as a picture: macOS Quick Look renders it
//! (`qlmanage -t`, WebKit for HTML — CSS, fonts, images) into a PNG on a thread, kept per file
//! and modification time in `<tmp>/foxlayers-quicklook/`. The PNG is then shown like any other
//! picture (`imagediff::images`). Other systems: `renders` is false and the file is shown as
//! source (with Open in browser for pages).

use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Extensions Quick Look turns into a picture worth showing.
const RENDERED: [&str; 5] = [".html", ".htm", ".svg", ".svgz", ".pdf"];
/// Pixel size of the render (its longer side).
const SIZE: u32 = 1400;
/// A render that takes longer than this is given up.
const TIMEOUT: Duration = Duration::from_secs(15);

/// A file that has a rendered look (on this system).
pub fn renders(path: &str) -> bool {
    cfg!(target_os = "macos") && {
        let lower = path.to_ascii_lowercase();
        RENDERED.iter().any(|e| lower.ends_with(e))
    }
}

/// A web page (Open in browser makes sense).
pub fn is_page(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".html", ".htm", ".svg"].iter().any(|e| lower.ends_with(e))
}

/// Where a render stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Got {
    Busy,
    /// The PNG of it.
    Ready(PathBuf),
    Failed(String),
}

type Key = (PathBuf, u64, u128);

fn cache() -> &'static Mutex<HashMap<Key, Got>> {
    static C: OnceLock<Mutex<HashMap<Key, Got>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The render of `abs` (started on a thread the first time it's asked for; a changed file is
/// rendered again).
pub fn get(ctx: &egui::Context, abs: &Path) -> Got {
    let Ok(md) = std::fs::metadata(abs) else {
        return Got::Failed("The file isn't there".into());
    };
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key: Key = (abs.to_path_buf(), md.len(), mtime);
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(g) = c.get(&key) {
        return g.clone();
    }
    c.insert(key.clone(), Got::Busy);
    drop(c);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let got = match render(&key.0, &out_dir(&key)) {
            Ok(png) => Got::Ready(png),
            Err(e) => Got::Failed(e),
        };
        cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, got);
        ctx.request_repaint();
    });
    Got::Busy
}

/// A folder of its own per file version (Quick Look names the PNG after the file).
fn out_dir(key: &Key) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    std::env::temp_dir()
        .join("foxlayers-quicklook")
        .join(format!("{:016x}", h.finish()))
}

/// `qlmanage -t -s <SIZE> -o <dir> <file>` → `<dir>/<file name>.png`.
fn render(abs: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = abs
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or("no file name")?;
    let png = dir.join(format!("{name}.png"));
    let cut = dir.join(format!("{name}.cut.png"));
    if cut.exists() {
        return Ok(cut);
    }
    let mut child = std::process::Command::new("qlmanage")
        .args(["-t", "-s", &SIZE.to_string(), "-o"])
        .arg(dir)
        .arg(abs)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Quick Look isn't available: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > TIMEOUT => {
                let _ = child.kill();
                return Err("Rendering took too long".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(e.to_string()),
        }
    }
    // Quick Look's service may still be writing it: wait until its size settles
    let mut last = None;
    for _ in 0..50 {
        let len = std::fs::metadata(&png).ok().map(|m| m.len());
        if len.is_some() && len == last {
            break;
        }
        last = len;
        std::thread::sleep(Duration::from_millis(60));
    }
    if !png.exists() {
        return Err("Quick Look couldn't render it".into());
    }
    Ok(trim(&png, &cut).unwrap_or(png))
}

/// The render cut down to what's on it, as `cut`: Quick Look draws a page at the top left of a
/// big square (the rest is its background), which shows tiny in a thumbnail. None = nothing to
/// cut (or it couldn't be read).
fn trim(png: &Path, cut: &Path) -> Option<PathBuf> {
    let img = image::open(png).ok()?.to_rgba8();
    let (x, y, w, h) = content_box(&img)?;
    image::imageops::crop_imm(&img, x, y, w, h)
        .to_image()
        .save(cut)
        .ok()?;
    Some(cut.to_path_buf())
}

/// The box around everything that differs from the background (the top-left pixel), with a
/// margin; None when that's (almost) the whole picture or there's nothing on it.
pub fn content_box(img: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let bg = img.get_pixel(0, 0).0;
    let differs = |p: &image::Rgba<u8>| {
        p.0.iter()
            .zip(bg.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap_or(0)
            > 4
    };
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if differs(p) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 < x0 || y1 < y0 {
        return None;
    }
    let pad = (w.max(h) / 40).max(8);
    let (x0, y0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
    let (x1, y1) = ((x1 + pad).min(w - 1), (y1 + pad).min(h - 1));
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    // nothing to gain
    if cw * ch > w * h * 9 / 10 {
        return None;
    }
    Some((x0, y0, cw, ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_background_around_a_page_is_cut_off() {
        let mut img = image::RgbaImage::from_pixel(400, 400, image::Rgba([246, 248, 246, 255]));
        for x in 40..200 {
            for y in 30..90 {
                img.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let (x, y, w, h) = content_box(&img).unwrap();
        assert!(
            x <= 40 && y <= 30 && x + w >= 200 && y + h >= 90,
            "{x} {y} {w} {h}"
        );
        assert!(w < 220 && h < 120, "only the content and a margin");
        // all background, or content everywhere: left alone
        let plain = image::RgbaImage::from_pixel(50, 50, image::Rgba([0, 0, 0, 255]));
        assert_eq!(content_box(&plain), None);
    }

    #[test]
    fn which_files_render() {
        assert_eq!(renders("site/index.HTML"), cfg!(target_os = "macos"));
        assert_eq!(renders("logo.svg"), cfg!(target_os = "macos"));
        assert_eq!(renders("spec.pdf"), cfg!(target_os = "macos"));
        assert!(!renders("main.rs") && !renders("photo.png"));
        assert!(is_page("a/b.htm") && is_page("x.svg") && !is_page("x.pdf"));
    }

    /// A real page rendered by Quick Look (macOS only).
    #[test]
    #[cfg(target_os = "macos")]
    fn renders_a_page_to_a_png() {
        let d = tempfile::tempdir().unwrap();
        let page = d.path().join("page.html");
        std::fs::write(
            &page,
            "<!doctype html><meta charset=utf-8><body style='background:#1f6b4f'><h1>ทดสอบ</h1>",
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut got = get(&ctx, &page);
        for _ in 0..300 {
            if got != Got::Busy {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            got = get(&ctx, &page);
        }
        let Got::Ready(png) = got else {
            panic!("{got:?}");
        };
        // cut down to the heading on its background, still a real picture
        let img = image::open(&png).unwrap();
        assert!(img.width() >= 20 && img.height() >= 20, "{png:?}");
    }
}
