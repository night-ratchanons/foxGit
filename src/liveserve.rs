//! Live preview of a folder's own pages: a small web server on 127.0.0.1 per folder (a chat's
//! copy of the project, or the project itself) that hands out its files as they are on disk. A
//! page an agent made (`mockups/index.html`) opens in the Preview tab's browser — or any browser
//! — with its CSS, scripts and pictures, and reloads by itself when one of the files it loaded
//! changes.
//!
//! Every HTML page gets one `<script src="/__foxlayers/live.js?g=N">` (an outside file, so a page
//! with a Content-Security-Policy of `'self'` still runs it) that asks `/__foxlayers/live` every
//! 0.7 s for the folder's change count; the server answers by looking at the files it handed out
//! (size and modification time) — no file watcher. Only loopback, only that folder (no `..`, no
//! `.git`, no `.env`, no symlinks out of it), and only requests addressed to 127.0.0.1 /
//! localhost, so another site can't reach it through DNS rebinding.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// A folder being served.
struct Site {
    /// Canonical path of the folder.
    root: PathBuf,
    port: u16,
}

/// The files a site handed out, and how many times one of them changed since.
#[derive(Default)]
struct Seen {
    /// Path → what it was when handed out (None = it wasn't there).
    files: HashMap<PathBuf, Option<Stamp>>,
    gen: u64,
}

/// Size and modification time.
type Stamp = (u64, Option<SystemTime>);

/// Files remembered per site (a page with more than this just stops noticing the rest).
const MAX_SEEN: usize = 4000;

const LIVE: &str = "/__foxlayers/live";
const LIVE_JS: &str = "/__foxlayers/live.js";

fn sites() -> &'static Mutex<Vec<Site>> {
    static S: OnceLock<Mutex<Vec<Site>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// The address of `rel` (a path inside `root`, "" = the folder) on `root`'s server, started on
/// first use.
pub fn url_for(root: &Path, rel: &str) -> Result<String, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("Can't preview {}: {e}", root.display()))?;
    let port = port_of(&root)?;
    Ok(format!(
        "http://127.0.0.1:{port}/{}",
        encode_path(rel.trim_start_matches("./").trim_start_matches('/'))
    ))
}

/// The folder and the path in it that `url` shows, when it's one of these servers' addresses.
pub fn file_of(url: &str) -> Option<(PathBuf, String)> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, path) = rest.split_once('/').unwrap_or((rest, ""));
    let port: u16 = port.parse().ok()?;
    let path = path.split(['?', '#']).next().unwrap_or("");
    let rel = String::from_utf8(decode_path(path)?).ok()?;
    let s = sites().lock().unwrap_or_else(|e| e.into_inner());
    let site = s.iter().find(|s| s.port == port)?;
    Some((site.root.clone(), rel))
}

fn port_of(root: &Path) -> Result<u16, String> {
    let mut s = sites().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(site) = s.iter().find(|s| s.root == root) {
        return Ok(site.port);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Couldn't start the preview server: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Couldn't start the preview server: {e}"))?
        .port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let root2 = root.to_path_buf();
    std::thread::Builder::new()
        .name("live-preview".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let (root, seen) = (root2.clone(), seen.clone());
                let _ = std::thread::Builder::new()
                    .name("live-preview-req".into())
                    .spawn(move || handle(stream, &root, port, &seen));
            }
        })
        .map_err(|e| format!("Couldn't start the preview server: {e}"))?;
    s.push(Site {
        root: root.to_path_buf(),
        port,
    });
    Ok(port)
}

// ---------------------------------------------------------------------------
// One request
// ---------------------------------------------------------------------------

/// The parts of a request that matter here.
#[derive(Debug, PartialEq)]
struct Head {
    method: String,
    target: String,
    host: Option<String>,
}

/// The request line and the Host header (None = not HTTP, or too long).
fn read_head(r: &mut impl BufRead) -> Option<Head> {
    let mut lim = r.take(32 * 1024);
    let mut line = String::new();
    lim.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    parts.next().filter(|v| v.starts_with("HTTP/"))?;
    let mut host = None;
    for _ in 0..100 {
        line.clear();
        if lim.read_line(&mut line).ok()? == 0 {
            break;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                host = Some(v.trim().to_string());
            }
        }
    }
    Some(Head {
        method,
        target,
        host,
    })
}

/// The request was addressed to this computer (not a name that a site pointed here).
fn host_ok(host: Option<&str>, port: u16) -> bool {
    let Some(h) = host else { return false };
    let name = match h.rsplit_once(':') {
        Some((n, p)) if !n.is_empty() && !n.ends_with(':') => {
            if p.parse::<u16>().ok() != Some(port) {
                return false;
            }
            n
        }
        _ => h,
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

fn handle(stream: TcpStream, root: &Path, port: u16, seen: &Mutex<Seen>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let Ok(read) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read);
    let Some(head) = read_head(&mut reader) else {
        return;
    };
    let mut out = stream;
    let head_only = head.method == "HEAD";
    if head.method != "GET" && !head_only {
        let _ = respond(&mut out, 405, "text/plain", b"Only GET", head_only);
        return;
    }
    if !host_ok(head.host.as_deref(), port) {
        let _ = respond(&mut out, 403, "text/plain", b"Not for this host", head_only);
        return;
    }
    let (path, query) = match head.target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (head.target.as_str(), ""),
    };
    let path = path.split('#').next().unwrap_or("");
    if path == LIVE {
        let g = check(seen);
        let _ = respond(
            &mut out,
            200,
            "text/plain",
            g.to_string().as_bytes(),
            head_only,
        );
        return;
    }
    if path == LIVE_JS {
        let g: u64 = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("g="))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let js = LIVE_SCRIPT.replace("__GEN__", &g.to_string());
        let _ = respond(&mut out, 200, "text/javascript", js.as_bytes(), head_only);
        return;
    }
    match resolve(root, path) {
        Err(code) => {
            // a file a page asked for that isn't there yet: noticed once it is
            if code == 404 {
                if let Some(p) = inside(root, path) {
                    remember(seen, p, None);
                }
            }
            let msg: &[u8] = match code {
                403 => b"Not shown in the preview",
                _ => b"Not found",
            };
            let _ = respond(&mut out, code, "text/plain", msg, head_only);
        }
        Ok(Found::Redirect(to)) => {
            let _ = write!(
                out,
                "HTTP/1.1 301 Moved Permanently\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
        Ok(Found::Listing(dir)) => {
            let html = listing(root, &dir);
            let _ = respond(
                &mut out,
                200,
                "text/html; charset=utf-8",
                html.as_bytes(),
                head_only,
            );
        }
        Ok(Found::File(file)) => send_file(&mut out, &file, seen, head_only),
    }
}

/// A file: pages with the live script, the rest as they are.
fn send_file(out: &mut TcpStream, file: &Path, seen: &Mutex<Seen>, head_only: bool) {
    let ctype = content_type(file);
    let Ok(md) = std::fs::metadata(file) else {
        let _ = respond(out, 404, "text/plain", b"Not found", head_only);
        return;
    };
    if ctype.starts_with("text/html") {
        // the count this page starts from: what changed before it was asked for doesn't count
        let g = check(seen);
        remember(seen, file.to_path_buf(), Some(stamp(&md)));
        match std::fs::read(file) {
            Ok(b) => {
                let body = inject(&b, g);
                let _ = respond(out, 200, ctype, &body, head_only);
            }
            Err(_) => {
                let _ = respond(out, 500, "text/plain", b"Can't read the file", head_only);
            }
        }
        return;
    }
    remember(seen, file.to_path_buf(), Some(stamp(&md)));
    let Ok(mut f) = std::fs::File::open(file) else {
        let _ = respond(out, 500, "text/plain", b"Can't read the file", head_only);
        return;
    };
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        md.len()
    );
    if !head_only {
        let _ = std::io::copy(&mut f, out);
    }
}

fn respond(
    out: &mut TcpStream,
    code: u16,
    ctype: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    write!(
        out,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if !head_only {
        out.write_all(body)?;
    }
    out.flush()
}

// ---------------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------------

fn stamp(md: &std::fs::Metadata) -> Stamp {
    (md.len(), md.modified().ok())
}

fn remember(seen: &Mutex<Seen>, path: PathBuf, st: Option<Stamp>) {
    let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
    if s.files.len() < MAX_SEEN || s.files.contains_key(&path) {
        s.files.insert(path, st);
    }
}

/// Look at the files handed out: one changed (or came, or went) → the count goes up.
fn check(seen: &Mutex<Seen>) -> u64 {
    let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed = false;
    for (path, was) in s.files.iter_mut() {
        let now = std::fs::metadata(path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| stamp(&m));
        if now != *was {
            *was = now;
            changed = true;
        }
    }
    if changed {
        s.gen += 1;
    }
    s.gen
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Found {
    File(PathBuf),
    /// A folder asked for without its trailing slash (relative links need it).
    Redirect(String),
    /// A folder without an index.html.
    Listing(PathBuf),
}

/// The path a request names inside `root` (not checked on disk), None when it leaves it.
fn inside(root: &Path, target: &str) -> Option<PathBuf> {
    let bytes = decode_path(target)?;
    let s = String::from_utf8(bytes).ok()?;
    let mut p = root.to_path_buf();
    for part in s.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ if part.contains('\\') || part.contains('\0') => return None,
            _ => p.push(part),
        }
    }
    Some(p)
}

/// What a request's path is in `root`: 403 for what the preview never shows (`..`, `.git`,
/// `.env…`, a link out of the folder), 404 for what isn't there.
fn resolve(root: &Path, target: &str) -> Result<Found, u16> {
    let p = inside(root, target).ok_or(403u16)?;
    let rel = p.strip_prefix(root).map_err(|_| 403u16)?;
    if rel.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s == ".git" || s.starts_with(".env")
    }) {
        return Err(403);
    }
    let real = p.canonicalize().map_err(|_| 404u16)?;
    if !real.starts_with(root) {
        return Err(403);
    }
    if real.is_dir() {
        if !target.ends_with('/') {
            return Ok(Found::Redirect(format!("{target}/")));
        }
        for index in ["index.html", "index.htm"] {
            let f = real.join(index);
            if f.is_file() {
                return Ok(Found::File(f));
            }
        }
        return Ok(Found::Listing(real));
    }
    Ok(Found::File(real))
}

/// A folder's files as links (folders first).
fn listing(root: &Path, dir: &Path) -> String {
    let mut names: Vec<(bool, String)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (!e.path().is_dir(), name)
                })
                .filter(|(_, n)| n != ".git" && !n.starts_with(".env"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let title = dir
        .strip_prefix(root)
        .map(|r| format!("/{}", r.to_string_lossy()))
        .unwrap_or_else(|_| "/".into());
    let mut html = format!(
        "<!doctype html><meta charset=utf-8><title>{t}</title><body style=\"font:14px -apple-system,system-ui,sans-serif;margin:24px;line-height:1.7\"><h3>{t}</h3>",
        t = escape(&title)
    );
    if dir != root {
        html.push_str("<div><a href=\"../\">../</a></div>");
    }
    for (file, name) in names {
        let slash = if file { "" } else { "/" };
        html.push_str(&format!(
            "<div><a href=\"{}{slash}\">{}{slash}</a></div>",
            encode_path(&name),
            escape(&name)
        ));
    }
    html
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Percent-encoding of a path (UTF-8; `/` kept).
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `%xx` → bytes (None = a broken escape).
fn decode_path(path: &str) -> Option<Vec<u8>> {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

fn content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "xml" => "application/xml",
        "txt" | "md" | "csv" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------------
// The live script
// ---------------------------------------------------------------------------

/// A page with the live script: before its last `</body>`, else at the end.
fn inject(html: &[u8], gen: u64) -> Vec<u8> {
    let tag = format!("<script src=\"{LIVE_JS}?g={gen}\"></script>");
    let lower = html.to_ascii_lowercase();
    let at = lower
        .windows(7)
        .rposition(|w| w == b"</body>")
        .unwrap_or(html.len());
    let mut out = Vec::with_capacity(html.len() + tag.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// Asks for the change count now and then; a higher one than the page started from reloads it.
const LIVE_SCRIPT: &str = r#"(function () {
  if (window.__foxLive) return;
  window.__foxLive = true;
  var g = __GEN__;
  var tick = function () {
    fetch('/__foxlayers/live', { cache: 'no-store' })
      .then(function (r) { return r.text(); })
      .then(function (v) {
        if (+v > g) { location.reload(); } else { setTimeout(tick, 700); }
      }, function () { setTimeout(tick, 2000); });
  };
  setTimeout(tick, 700);
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "foxlayers-live-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    /// One request → (status code, body).
    fn get(url: &str, host: Option<&str>) -> (u16, String) {
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_once('/').unwrap();
        let mut s = TcpStream::connect(addr).unwrap();
        let host = host.unwrap_or(addr);
        write!(s, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let code = resp[9..12].parse().unwrap();
        let body = resp
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        (code, body)
    }

    #[test]
    fn paths_are_encoded_and_decoded() {
        let p = "mockups/หน้า แทง/index.html";
        let e = encode_path(p);
        assert!(!e.contains(' ') && e.starts_with("mockups/%E0"));
        assert_eq!(String::from_utf8(decode_path(&e).unwrap()).unwrap(), p);
        assert_eq!(decode_path("a%2"), None);
        assert_eq!(decode_path("a%zz"), None);
        assert_eq!(encode_path(".foxgit/a.png"), ".foxgit/a.png");
    }

    #[test]
    fn requests_are_read() {
        let raw = "GET /a/b.html?x=1 HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nAccept: */*\r\n\r\n";
        let h = read_head(&mut BufReader::new(raw.as_bytes())).unwrap();
        assert_eq!(
            h,
            Head {
                method: "GET".into(),
                target: "/a/b.html?x=1".into(),
                host: Some("127.0.0.1:5000".into())
            }
        );
        assert_eq!(read_head(&mut BufReader::new("hello\r\n".as_bytes())), None);
        // only what's addressed to this computer, on this port
        assert!(host_ok(Some("127.0.0.1:5000"), 5000));
        assert!(host_ok(Some("localhost:5000"), 5000));
        assert!(host_ok(Some("[::1]:5000"), 5000));
        assert!(!host_ok(Some("127.0.0.1:5001"), 5000));
        assert!(!host_ok(Some("evil.example:5000"), 5000));
        assert!(!host_ok(None, 5000));
    }

    #[test]
    fn the_script_goes_before_the_last_body_end() {
        let out = String::from_utf8(inject(b"<html><BODY>hi</BODY></html>", 3)).unwrap();
        assert_eq!(
            out,
            "<html><BODY>hi<script src=\"/__foxlayers/live.js?g=3\"></script></BODY></html>"
        );
        let out = String::from_utf8(inject(b"<p>no body", 0)).unwrap();
        assert!(out.ends_with("live.js?g=0\"></script>"));
    }

    #[test]
    fn only_the_folder_is_served() {
        let d = temp();
        std::fs::create_dir_all(d.join("site/sub")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("site/index.html"), "<p>hi").unwrap();
        std::fs::write(d.join("site/sub/a.css"), "p{}").unwrap();
        std::fs::write(d.join(".git/config"), "secret").unwrap();
        std::fs::write(d.join(".env.local"), "KEY=1").unwrap();
        assert_eq!(
            resolve(&d, "/site/"),
            Ok(Found::File(d.join("site/index.html")))
        );
        assert_eq!(resolve(&d, "/site"), Ok(Found::Redirect("/site/".into())));
        assert_eq!(
            resolve(&d, "/site/sub/"),
            Ok(Found::Listing(d.join("site/sub")))
        );
        assert_eq!(resolve(&d, "/site/../site/index.html"), Err(403));
        assert_eq!(resolve(&d, "/site/%2e%2e/.git/config"), Err(403));
        assert_eq!(resolve(&d, "/.git/config"), Err(403));
        assert_eq!(resolve(&d, "/.env.local"), Err(403));
        assert_eq!(resolve(&d, "/nope.html"), Err(404));
        #[cfg(unix)]
        {
            let out = temp();
            std::fs::write(out.join("x.txt"), "outside").unwrap();
            std::os::unix::fs::symlink(&out, d.join("link")).unwrap();
            assert_eq!(resolve(&d, "/link/x.txt"), Err(403));
            let _ = std::fs::remove_dir_all(&out);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_page_is_served_and_its_changes_are_noticed() {
        let d = temp();
        std::fs::create_dir_all(d.join("mock up")).unwrap();
        std::fs::write(
            d.join("mock up/index.html"),
            "<html><body><link rel=stylesheet href=style.css></body></html>",
        )
        .unwrap();
        std::fs::write(d.join("mock up/style.css"), "body{color:red}").unwrap();
        let url = url_for(&d, "mock up/index.html").unwrap();
        assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/mock%20up/index.html"));
        assert_eq!(
            url_for(&d, "").unwrap(),
            url.replace("mock%20up/index.html", "")
        );
        assert_eq!(
            file_of(&url),
            Some((d.clone(), "mock up/index.html".into()))
        );
        assert_eq!(file_of("http://localhost:5173/"), None);
        let base = url.trim_end_matches("index.html");
        // the page, with the live script
        let (code, body) = get(&url, None);
        assert_eq!(code, 200);
        assert!(body.contains("<script src=\"/__foxlayers/live.js?g=0\"></script></body>"));
        let (code, css) = get(&format!("{base}style.css"), None);
        assert_eq!((code, css.as_str()), (200, "body{color:red}"));
        let live = format!("{}__foxlayers/live", base.trim_end_matches("mock%20up/"));
        assert_eq!(get(&live, None).1, "0");
        // the stylesheet changes: the count goes up once
        std::fs::write(d.join("mock up/style.css"), "body{color:green;margin:0}").unwrap();
        assert_eq!(get(&live, None).1, "1");
        assert_eq!(get(&live, None).1, "1");
        // a file the page asked for comes: noticed too
        let (code, _) = get(&format!("{base}logo.png"), None);
        assert_eq!(code, 404);
        std::fs::write(d.join("mock up/logo.png"), "png").unwrap();
        assert_eq!(get(&live, None).1, "2");
        // the script itself
        let (code, js) = get(&format!("{}?g=2", live.replace("/live", "/live.js")), None);
        assert_eq!(code, 200);
        assert!(js.contains("var g = 2;"));
        // another name for this computer (DNS rebinding) is refused
        assert_eq!(get(&url, Some("evil.example")).0, 403);
        let _ = std::fs::remove_dir_all(&d);
    }
}
