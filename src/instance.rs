//! Single instance: a second `foxlayers <path>` hands its folders to the running window (as new
//! tabs) and exits. The running app listens on a localhost port written, with a random token, to
//! `<app data>/instance` (readable by the user only).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::OnceLock;
use std::time::Duration;

const MAGIC: &str = "FOXGIT1";

/// Repainted when another instance sends folders (set once the window exists).
pub static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

pub fn lock_path() -> Option<PathBuf> {
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("instance"))
}

fn token() -> String {
    let mut s = String::new();
    for i in 0..2u8 {
        let mut h = RandomState::new().build_hasher();
        h.write_u8(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

/// Give `paths` to the FoxLayers that is already running. `true` = it took them (exit now).
pub fn forward(lock: &Path, paths: &[String]) -> bool {
    let Ok(text) = std::fs::read_to_string(lock) else {
        return false;
    };
    let mut it = text.split_whitespace();
    let (Some(port), Some(tok)) = (it.next().and_then(|p| p.parse::<u16>().ok()), it.next()) else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let mut msg = format!("{MAGIC} {tok}\n");
    for p in paths {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
        msg.push_str(&abs.display().to_string().replace('\n', " "));
        msg.push('\n');
    }
    msg.push('\n');
    if s.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).is_ok() && reply.trim() == "ok"
}

/// Why a CLI command couldn't be delivered.
#[derive(Debug, PartialEq)]
pub enum RequestError {
    /// No FoxLayers is listening (not started, or quit).
    NotRunning,
    Failed(String),
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestError::NotRunning => write!(
                f,
                "FoxLayers isn't running — start it with `foxlayers open <folder>`"
            ),
            RequestError::Failed(e) => write!(f, "{e}"),
        }
    }
}

/// Send one command line (`cli::encode`) to the running FoxLayers and return its answer line.
pub fn request(lock: &Path, line: &str) -> Result<String, RequestError> {
    let text = std::fs::read_to_string(lock).map_err(|_| RequestError::NotRunning)?;
    let mut it = text.split_whitespace();
    let (Some(port), Some(tok)) = (it.next().and_then(|p| p.parse::<u16>().ok()), it.next()) else {
        return Err(RequestError::NotRunning);
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(400))
        .map_err(|_| RequestError::NotRunning)?;
    // the app may need a moment (it answers between frames), the listener gives up at 20 s
    let _ = s.set_read_timeout(Some(Duration::from_secs(25)));
    let msg = format!("{MAGIC} {tok}\n{}\n\n", line.replace('\n', " "));
    s.write_all(msg.as_bytes())
        .map_err(|e| RequestError::Failed(e.to_string()))?;
    let mut reply = String::new();
    match BufReader::new(s).read_line(&mut reply) {
        Ok(n) if n > 0 => Ok(reply.trim_end().to_string()),
        // a wrong token (an old lock file of a FoxLayers that's gone) closes the connection
        Ok(_) => Err(RequestError::NotRunning),
        Err(e) => Err(RequestError::Failed(format!(
            "no answer from FoxLayers: {e}"
        ))),
    }
}

/// Become the instance others talk to. Paths arrive on the returned channel.
pub fn listen(lock: &Path) -> Option<Receiver<Vec<String>>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let tok = token();
    if let Some(dir) = lock.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    write_private(lock, &format!("{port} {tok}\n")).ok()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
            let mut r = BufReader::new(match conn.try_clone() {
                Ok(c) => c,
                Err(_) => continue,
            });
            let mut first = String::new();
            if r.read_line(&mut first).is_err() || first.trim() != format!("{MAGIC} {tok}") {
                continue;
            }
            let mut paths = Vec::new();
            loop {
                let mut l = String::new();
                match r.read_line(&mut l) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if l.trim_end_matches(['\n', '\r']).is_empty() => break,
                    Ok(_) => paths.push(l.trim_end_matches(['\n', '\r']).to_string()),
                }
            }
            let mut conn = conn;
            // a command from the `foxlayers` CLI (`@{json}`, cli.rs): answered with one JSON line
            if let Some(req) = paths.first().and_then(|l| crate::cli::decode(l)) {
                std::thread::spawn(move || {
                    let reply = crate::cli::answer(req);
                    let _ = conn.write_all(format!("{reply}\n").as_bytes());
                });
                continue;
            }
            let _ = conn.write_all(b"ok\n");
            if tx.send(paths).is_err() {
                break;
            }
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint();
            }
        }
    });
    Some(rx)
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_instance_hands_over_paths() {
        let t = tempfile::tempdir().unwrap();
        let lock = t.path().join("instance");
        assert!(!forward(&lock, &["x".into()]), "nobody is listening yet");
        let rx = listen(&lock).unwrap();
        let dir = t.path().join("my repo ไทย");
        std::fs::create_dir(&dir).unwrap();
        assert!(forward(&lock, &[dir.display().to_string()]));
        let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            got,
            [std::fs::canonicalize(&dir).unwrap().display().to_string()]
        );
        // a wrong token is ignored
        let text = std::fs::read_to_string(&lock).unwrap();
        let port = text.split_whitespace().next().unwrap();
        std::fs::write(&lock, format!("{port} nope\n")).unwrap();
        assert!(!forward(&lock, &[]));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn cli_commands_get_answers_next_to_old_style_paths() {
        use crate::cli::{encode, parse_reply, Reply, Request};
        let t = tempfile::tempdir().unwrap();
        let lock = t.path().join("instance");
        assert_eq!(
            request(&lock, &encode(&Request::Status)),
            Err(RequestError::NotRunning)
        );
        let rx = listen(&lock).unwrap();
        // the "app": answers what arrives between its frames
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = done.clone();
        let app = std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                for p in crate::cli::take_pending() {
                    let r = match &p.req {
                        Request::Status => Reply::ok(serde_json::json!([{ "name": "shop" }])),
                        other => Reply::err(format!("can't {other:?}")),
                    };
                    p.answer(r);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let reply = parse_reply(&request(&lock, &encode(&Request::Status)).unwrap()).unwrap();
        assert!(reply.ok);
        assert_eq!(reply.data[0]["name"], "shop");
        let reply = parse_reply(&request(&lock, &encode(&Request::AgentList)).unwrap()).unwrap();
        assert_eq!(reply.error.as_deref(), Some("can't AgentList"));
        // ping: answered by the listener itself
        let reply = parse_reply(&request(&lock, &encode(&Request::Ping)).unwrap()).unwrap();
        assert!(reply.ok && reply.data["version"].is_string());
        // a broken request gets an error, not silence
        let reply = parse_reply(&request(&lock, "@{\"cmd\":\"fly\"}").unwrap()).unwrap();
        assert!(!reply.ok);
        // the old protocol still works on the same port
        let dir = t.path().join("repo");
        std::fs::create_dir(&dir).unwrap();
        assert!(forward(&lock, &[dir.display().to_string()]));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().len(), 1);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        app.join().unwrap();
    }
}
