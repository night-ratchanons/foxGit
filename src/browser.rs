//! The in-app browser of an agent chat's Preview tab: a native web view (WKWebView through
//! wry, macOS) laid over a rect of the window.
//!
//! The UI asks for a view while drawing — [`place`] (key, rect, address) and [`command`] —, and
//! the app puts the views where they were asked for once the frame is drawn ([`sync`], which
//! needs the window): made on first use, moved, hidden when nobody asked for them this frame or
//! when something of egui's lies over them (a window, a popup, a modal — a native view always
//! covers egui's drawing). What the page reports — its address, the element picked with Pick,
//! console errors and warnings — comes back through [`take_events`]. Elsewhere than macOS the
//! Preview tab offers Open in browser instead ([`supported`] = false).

use eframe::egui;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

/// What the UI asks a view to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Load(String),
    Reload,
    Back,
    Forward,
    /// Pick element mode on / off.
    Pick(bool),
    /// A picture of the page (a rect of it in CSS pixels, None = what's in view); `what` comes
    /// back with it (the element's selector, "" = the page).
    Snapshot {
        rect: Option<[f64; 4]>,
        what: String,
    },
}

/// What a page reported.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Event {
    /// Its address changed (a link, a redirect, history).
    Location(String),
    /// Pick element: the element clicked — a CSS selector, its text, its place and size in
    /// CSS pixels (from the top left of what's in view).
    Picked {
        selector: String,
        text: String,
        origin: (f64, f64),
        size: (u32, u32),
    },
    /// A picture asked for with `Cmd::Snapshot` (PNG bytes) and its `what`.
    Snapshot { png: Vec<u8>, what: String },
    /// `console.error` / `console.warn`, an uncaught error or rejected promise.
    Console { error: bool, text: String },
}

/// The built-in browser exists here (macOS for now).
pub fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// A view no one asked for this long is closed.
const IDLE: Duration = Duration::from_secs(300);

struct Slot {
    #[cfg(target_os = "macos")]
    view: Option<wry::WebView>,
    /// The address loaded (or to load when the view is made).
    url: String,
    /// Asked for this frame: where (egui points).
    want: Option<egui::Rect>,
    cmds: Vec<Cmd>,
    seen: Instant,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl Slot {
    fn new(url: &str) -> Slot {
        let (tx, rx) = channel();
        Slot {
            #[cfg(target_os = "macos")]
            view: None,
            url: url.to_string(),
            want: None,
            cmds: Vec::new(),
            seen: Instant::now(),
            tx,
            rx,
        }
    }
}

/// The views, per key. At the end of the process the views are let go of without dropping
/// them: a `WebView` dropped while the main thread's thread-locals are being torn down reaches
/// wry's own (gone already) and aborts the process — a crash on every quit after a preview.
#[derive(Default)]
struct Slots(HashMap<u64, Slot>);

impl std::ops::Deref for Slots {
    type Target = HashMap<u64, Slot>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Slots {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for Slots {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        for (_, mut slot) in self.0.drain() {
            if let Some(v) = slot.view.take() {
                std::mem::forget(v);
            }
        }
    }
}

thread_local! {
    static SLOTS: RefCell<Slots> = RefCell::new(Slots::default());
}

/// While drawing: browser `key` (a chat id) shows `url` over `rect` this frame.
pub fn place(key: u64, rect: egui::Rect, url: &str) {
    SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        let slot = s.entry(key).or_insert_with(|| Slot::new(url));
        if slot.url.is_empty() && !url.is_empty() {
            slot.url = url.to_string();
            slot.cmds.push(Cmd::Load(url.to_string()));
        }
        slot.want = Some(rect);
        slot.seen = Instant::now();
    });
}

/// Ask browser `key` to do something (it happens in [`sync`]).
pub fn command(key: u64, cmd: Cmd) {
    SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        let url = match &cmd {
            Cmd::Load(u) => u.clone(),
            _ => String::new(),
        };
        let slot = s.entry(key).or_insert_with(|| Slot::new(&url));
        if let Cmd::Load(u) = &cmd {
            slot.url = u.clone();
        }
        slot.cmds.push(cmd);
    });
}

/// What browser `key`'s page reported since the last call.
pub fn take_events(key: u64) -> Vec<Event> {
    SLOTS.with(|s| {
        s.borrow()
            .get(&key)
            .map(|slot| slot.rx.try_iter().collect())
            .unwrap_or_default()
    })
}

/// After the frame: make, move, show and hide the views. Views covered by something of
/// egui's (a window, a popup, a modal) hide until it's gone.
pub fn sync(frame: &eframe::Frame, ctx: &egui::Context) {
    let overlays = overlays(ctx);
    let zoom = ctx.zoom_factor();
    SLOTS.with(|s| {
        let mut slots = s.borrow_mut();
        slots.retain(|_, slot| slot.want.is_some() || slot.seen.elapsed() < IDLE);
        for slot in slots.values_mut() {
            let want = slot
                .want
                .take()
                .filter(|r| r.width() >= 40.0 && r.height() >= 40.0)
                .filter(|r| !overlays.iter().any(|o| o.intersects(*r)));
            show(frame, slot, want, zoom);
        }
    });
}

/// Rects of egui's windows, popups and modals on screen (tooltips don't count).
fn overlays(ctx: &egui::Context) -> Vec<egui::Rect> {
    let modal = ctx.memory(|m| m.top_modal_layer().is_some());
    if modal {
        return vec![egui::Rect::EVERYTHING];
    }
    ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground))
            .filter_map(|l| m.area_rect(l.id))
            .collect()
    })
}

#[cfg(target_os = "macos")]
fn show(frame: &eframe::Frame, slot: &mut Slot, want: Option<egui::Rect>, zoom: f32) {
    use wry::dpi::{LogicalPosition, LogicalSize};
    let Some(rect) = want else {
        if let Some(v) = &slot.view {
            let _ = v.set_visible(false);
        }
        return;
    };
    let bounds = wry::Rect {
        position: LogicalPosition::new(rect.min.x * zoom, rect.min.y * zoom).into(),
        size: LogicalSize::new(rect.width() * zoom, rect.height() * zoom).into(),
    };
    if slot.view.is_none() {
        let tx = slot.tx.clone();
        let mut b = wry::WebViewBuilder::new()
            .with_bounds(bounds)
            .with_initialization_script(INIT_JS)
            .with_ipc_handler(move |req: wry::http::Request<String>| {
                if let Some(e) = parse_message(req.body()) {
                    let _ = tx.send(e);
                }
            });
        b = if slot.url.is_empty() {
            b.with_html(BLANK)
        } else {
            b.with_url(&slot.url)
        };
        match b.build_as_child(frame) {
            Ok(v) => slot.view = Some(v),
            Err(e) => {
                let _ = slot.tx.send(Event::Console {
                    error: true,
                    text: format!("FoxLayers couldn't open the preview: {e}"),
                });
                return;
            }
        }
        // what was asked before the view existed is in its first page already
        slot.cmds.retain(|c| !matches!(c, Cmd::Load(_)));
    }
    let Some(v) = &slot.view else { return };
    let _ = v.set_bounds(bounds);
    let _ = v.set_visible(true);
    for c in slot.cmds.drain(..) {
        let _ = match c {
            Cmd::Load(u) => v.load_url(&u),
            Cmd::Reload => v.reload(),
            Cmd::Back => v.evaluate_script("history.back()"),
            Cmd::Forward => v.evaluate_script("history.forward()"),
            Cmd::Pick(on) => {
                v.evaluate_script(&format!("window.__foxPick && window.__foxPick({on})"))
            }
            Cmd::Snapshot { rect, what } => {
                snapshot(v, rect, what, slot.tx.clone());
                Ok(())
            }
        };
    }
}

/// A picture of the page (or of `rect` of it) → `Event::Snapshot` with PNG bytes, when WebKit
/// has made it (its completion handler runs on the main thread, later).
#[cfg(target_os = "macos")]
fn snapshot(view: &wry::WebView, rect: Option<[f64; 4]>, what: String, tx: Sender<Event>) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSDictionary, NSError};
    use objc2_web_kit::WKSnapshotConfiguration;
    use wry::WebViewExtMacOS;
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let wk = view.webview();
    let conf = unsafe { WKSnapshotConfiguration::new(mtm) };
    if let Some([x, y, w, h]) = rect {
        unsafe {
            conf.setRect(CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)));
        }
    }
    let block = block2::RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
        // SAFETY: WebKit hands a valid image (or null) for the call's duration
        let png = unsafe { img.as_ref() }.and_then(|img| {
            let tiff = img.TIFFRepresentation()?;
            let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
            let props = NSDictionary::new();
            let data = unsafe {
                rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
            }?;
            Some(data.to_vec())
        });
        let _ = tx.send(match png {
            Some(png) => Event::Snapshot {
                png,
                what: what.clone(),
            },
            None => Event::Console {
                error: true,
                text: "FoxLayers couldn't take a picture of the page".into(),
            },
        });
    });
    unsafe { wk.takeSnapshotWithConfiguration_completionHandler(Some(&conf), &block) };
}

#[cfg(not(target_os = "macos"))]
fn show(_frame: &eframe::Frame, slot: &mut Slot, _want: Option<egui::Rect>, _zoom: f32) {
    slot.cmds.clear();
}

/// A message `window.ipc.postMessage` sent (JSON from the page script).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_message(body: &str) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let text = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let num = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0).max(0.0) as u32;
    match v.get("t")?.as_str()? {
        "loc" => {
            Some(Event::Location(text("url"))).filter(|e| *e != Event::Location(String::new()))
        }
        "pick" => Some(Event::Picked {
            selector: text("selector"),
            text: text("text"),
            origin: (
                v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0),
                v.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0),
            ),
            size: (num("w"), num("h")),
        }),
        "console" => Some(Event::Console {
            error: v.get("error").and_then(|x| x.as_bool()).unwrap_or(true),
            text: text("text"),
        }),
        _ => None,
    }
}

/// What the address bar's text means: a scheme kept, local addresses over http, the rest over
/// https ("localhost:5173" → "http://localhost:5173").
pub fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() || s.contains("://") || s.starts_with("about:") {
        return s.to_string();
    }
    let host = s.split(['/', ':']).next().unwrap_or("");
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.starts_with("127.")
        || host == "0.0.0.0"
        || host.starts_with("192.168.")
        || host.starts_with("10.")
        || host.chars().all(|c| c.is_ascii_digit() || c == '.');
    format!("{}://{s}", if local { "http" } else { "https" })
}

/// The page shown before there's an address.
#[cfg(target_os = "macos")]
const BLANK: &str = r#"<html><body style="font:14px -apple-system,sans-serif;color:#889;display:grid;place-items:center;height:90vh">Type an address above, or start the dev server</body></html>"#;

/// Put in every page: tells FoxLayers its address, console errors / warnings and uncaught
/// errors, and does Pick element (a dashed box follows the pointer; a click reports the element
/// instead of clicking it).
#[cfg(target_os = "macos")]
const INIT_JS: &str = r#"(function () {
  if (window.__foxInit) return;
  window.__foxInit = true;
  var post = function (o) { try { window.ipc.postMessage(JSON.stringify(o)); } catch (e) {} };
  var where = function () { post({ t: 'loc', url: location.href }); };
  window.addEventListener('load', where);
  window.addEventListener('popstate', where);
  window.addEventListener('hashchange', where);
  var show = function (x) {
    if (typeof x === 'string') return x;
    if (x instanceof Error) return x.stack || x.message;
    try { return JSON.stringify(x); } catch (e) { return String(x); }
  };
  ['error', 'warn'].forEach(function (name) {
    var f = console[name];
    console[name] = function () {
      var a = Array.prototype.slice.call(arguments);
      post({ t: 'console', error: name === 'error', text: a.map(show).join(' ').slice(0, 2000) });
      return f.apply(console, a);
    };
  });
  window.addEventListener('error', function (e) {
    post({ t: 'console', error: true, text: (e.message || 'Error') + (e.filename ? ' (' + e.filename + ':' + e.lineno + ')' : '') });
  });
  window.addEventListener('unhandledrejection', function (e) {
    var r = e.reason;
    post({ t: 'console', error: true, text: 'Unhandled promise rejection: ' + (r && (r.stack || r.message) || r) });
  });
  var picking = false, box = null;
  var esc = function (s) { return window.CSS && CSS.escape ? CSS.escape(s) : s; };
  var selector = function (el) {
    var parts = [];
    while (el && el.nodeType === 1 && parts.length < 5) {
      if (el.id) { parts.unshift('#' + esc(el.id)); break; }
      var s = el.tagName.toLowerCase();
      var cls = Array.prototype.slice.call(el.classList, 0, 2);
      if (cls.length) s += '.' + cls.map(esc).join('.');
      var p = el.parentElement;
      if (p) {
        var same = Array.prototype.filter.call(p.children, function (c) { return c.tagName === el.tagName; });
        if (same.length > 1) s += ':nth-of-type(' + (same.indexOf(el) + 1) + ')';
      }
      parts.unshift(s);
      el = p;
    }
    return parts.join(' > ');
  };
  document.addEventListener('mousemove', function (e) {
    if (!picking) return;
    var r = e.target.getBoundingClientRect();
    if (!box) {
      box = document.createElement('div');
      box.style.cssText = 'position:fixed;z-index:2147483647;pointer-events:none;border:2px dashed #3b82f6;background:rgba(59,130,246,.08);border-radius:3px';
      document.documentElement.appendChild(box);
    }
    box.style.display = 'block';
    box.style.left = r.left + 'px'; box.style.top = r.top + 'px';
    box.style.width = r.width + 'px'; box.style.height = r.height + 'px';
  }, true);
  document.addEventListener('click', function (e) {
    if (!picking) return;
    e.preventDefault(); e.stopPropagation();
    var el = e.target, r = el.getBoundingClientRect();
    post({ t: 'pick', selector: selector(el), text: (el.innerText || el.value || '').trim().slice(0, 200), x: r.left, y: r.top, w: Math.round(r.width), h: Math.round(r.height) });
    window.__foxPick(false);
  }, true);
  window.__foxPick = function (on) {
    picking = on;
    document.documentElement.style.cursor = on ? 'crosshair' : '';
    if (!on && box) box.style.display = 'none';
  };
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_messages_are_read() {
        assert_eq!(
            parse_message(r#"{"t":"loc","url":"http://localhost:5173/checkout"}"#),
            Some(Event::Location("http://localhost:5173/checkout".into()))
        );
        assert_eq!(
            parse_message(
                r#"{"t":"pick","selector":"main > button.pay","text":"Pay ฿940","x":24,"y":310.5,"w":452.4,"h":46}"#
            ),
            Some(Event::Picked {
                selector: "main > button.pay".into(),
                text: "Pay ฿940".into(),
                origin: (24.0, 310.5),
                size: (452, 46),
            })
        );
        assert_eq!(
            parse_message(r#"{"t":"console","error":false,"text":"deprecated"}"#),
            Some(Event::Console {
                error: false,
                text: "deprecated".into()
            })
        );
        assert_eq!(parse_message(r#"{"t":"loc","url":""}"#), None);
        assert_eq!(parse_message(r#"{"t":"other"}"#), None);
        assert_eq!(parse_message("not json"), None);
    }

    #[test]
    fn addresses_get_a_scheme() {
        assert_eq!(normalize_url("localhost:5173"), "http://localhost:5173");
        assert_eq!(normalize_url("127.0.0.1:3000/x"), "http://127.0.0.1:3000/x");
        assert_eq!(normalize_url("app.localhost"), "http://app.localhost");
        assert_eq!(
            normalize_url("example.com/docs"),
            "https://example.com/docs"
        );
        assert_eq!(normalize_url("https://a.dev"), "https://a.dev");
        assert_eq!(normalize_url("  "), "");
    }
}
