//! File watcher for the active tab (`notify`): a save in the working copy (not in an ignored
//! path) refreshes the status; a change of HEAD / the index / refs inside `.git` (a commit or a
//! checkout in a terminal) refreshes the history too. Events are filtered on the watcher's
//! thread and debounced, so a build writing thousands of ignored files costs nothing.

use eframe::egui;
use notify::{RecursiveMode, Watcher as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Working-copy files.
    Files,
    /// HEAD, the index or refs (also refresh history).
    Git,
}

/// Does a change at `rel` (relative to the work tree) matter? Pure.
pub fn classify(rel: &Path, ignored: impl Fn(&Path) -> bool) -> Option<Change> {
    let mut parts = rel.components();
    let first = parts.next()?.as_os_str().to_string_lossy().to_string();
    if first == ".git" {
        let rest: PathBuf = parts.collect();
        let s = rest.to_string_lossy().replace('\\', "/");
        if s == "HEAD"
            || s == "index"
            || s == "MERGE_HEAD"
            || s.starts_with("refs/heads")
            || s.starts_with("refs/remotes")
            || s == "packed-refs"
        {
            return Some(Change::Git);
        }
        return None;
    }
    if ignored(rel) {
        return None;
    }
    Some(Change::Files)
}

pub struct Watcher {
    _w: notify::RecommendedWatcher,
    rx: Receiver<(Change, Instant)>,
    ctx: egui::Context,
    last: Option<Instant>,
    git: bool,
}

impl Watcher {
    pub fn new(root: &Path, ctx: &egui::Context) -> Option<Self> {
        let (tx, rx) = channel();
        let repo = git2::Repository::open(root).ok()?;
        let work = repo.workdir()?.to_path_buf();
        let ctx2 = ctx.clone();
        let base = work.canonicalize().unwrap_or(work.clone());
        let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else {
                return;
            };
            if matches!(ev.kind, notify::EventKind::Access(_)) {
                return;
            }
            for p in &ev.paths {
                let rel = p
                    .strip_prefix(&base)
                    .or_else(|_| p.strip_prefix(&work))
                    .map(Path::to_path_buf);
                let Ok(rel) = rel else {
                    continue;
                };
                if let Some(c) = classify(&rel, |r| repo.is_path_ignored(r).unwrap_or(false)) {
                    let _ = tx.send((c, Instant::now()));
                    ctx2.request_repaint_after(QUIET + Duration::from_millis(20));
                    break;
                }
            }
        })
        .ok()?;
        w.watch(root, RecursiveMode::Recursive).ok()?;
        Some(Self {
            _w: w,
            rx,
            ctx: ctx.clone(),
            last: None,
            git: false,
        })
    }

    /// A change to apply, once things have been quiet for a moment.
    pub fn poll(&mut self) -> Option<Change> {
        while let Ok((c, at)) = self.rx.try_recv() {
            self.last = Some(self.last.map_or(at, |l| l.max(at)));
            self.git |= c == Change::Git;
        }
        let t = self.last?;
        if t.elapsed() < QUIET {
            // look again when it has been quiet long enough
            self.ctx
                .request_repaint_after(QUIET - t.elapsed() + Duration::from_millis(10));
            return None;
        }
        self.last = None;
        Some(if std::mem::take(&mut self.git) {
            Change::Git
        } else {
            Change::Files
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        let never = |_: &Path| false;
        assert_eq!(
            classify(Path::new("src/main.rs"), never),
            Some(Change::Files)
        );
        assert_eq!(classify(Path::new(".git/HEAD"), never), Some(Change::Git));
        assert_eq!(
            classify(Path::new(".git/refs/heads/main"), never),
            Some(Change::Git)
        );
        assert_eq!(classify(Path::new(".git/objects/ab/cdef"), never), None);
        assert_eq!(classify(Path::new(".git/index.lock"), never), None);
        assert_eq!(
            classify(Path::new("target/debug/foo"), |p| p.starts_with("target")),
            None
        );
    }

    #[test]
    fn sees_a_saved_file() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(d)
            .status()
            .unwrap();
        std::fs::write(d.join(".gitignore"), "build/\n").unwrap();
        std::fs::create_dir(d.join("build")).unwrap();
        let ctx = egui::Context::default();
        let mut w = Watcher::new(d, &ctx).unwrap();
        // events for what was made before the watcher started can still trickle in (FSEvents
        // under load): let them pass first
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            let _ = w.poll();
        }
        std::fs::write(d.join("build/out.o"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(w.poll(), None, "ignored files don't count");
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        let mut got = None;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(c) = w.poll() {
                got = Some(c);
                break;
            }
        }
        assert_eq!(got, Some(Change::Files));
    }
}
