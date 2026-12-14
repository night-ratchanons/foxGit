//! Discarded chats, kept so they can still be found. When a chat goes (`Agents::remove` —
//! Discard, an automation's empty run, a right-here chat forgotten) its saved form
//! ([`SavedTask`], the same JSON as in FoxLayers' state) is written to
//! `<app data>/chat-archive/<id>-<unix secs>.json` — the time in the name, so a chat id used
//! again after a restart never overwrites an older one. At most [`MAX`] stay; the oldest go.
//! Nothing is written in tests ([`dir`] is None there).
//!
//! The archive is read on a thread the first time something searches it ([`entries`]) and kept
//! in memory; a chat discarded since goes straight into that copy. The chat search
//! (`chatsearch.rs`) scans the copy on a thread too.

use super::{AgentKind, Agents, Line, Role, SavedTask};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// Chats kept at most.
pub const MAX: usize = 500;

/// One discarded chat.
#[derive(Clone)]
pub struct Archived {
    /// Its file's name without `.json` (`<id>-<unix secs>`).
    pub key: String,
    /// When it was discarded (unix seconds).
    pub at: u64,
    pub task: SavedTask,
}

impl Archived {
    pub fn title(&self) -> &str {
        &self.task.title
    }

    pub fn repo(&self) -> &Path {
        &self.task.repo
    }

    pub fn branch(&self) -> &str {
        &self.task.branch
    }

    pub fn kind(&self) -> AgentKind {
        self.task.kind
    }

    pub fn log(&self) -> &[Line] {
        &self.task.log
    }

    /// The project's folder name.
    pub fn project(&self) -> String {
        project_name(&self.task.repo)
    }
}

/// A repository's folder name.
pub fn project_name(repo: &Path) -> String {
    repo.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| repo.display().to_string())
}

/// `<app data>/chat-archive` (None in tests: they never touch it).
pub fn dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("chat-archive"))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The key (file name without `.json`) of chat `id` discarded at `at`.
pub fn key_for(id: u64, at: u64) -> String {
    format!("{id}-{at}")
}

/// (chat id, when) from a key; a plain `<id>` too (when = None: the file's time).
pub fn parse_key(stem: &str) -> Option<(u64, Option<u64>)> {
    match stem.split_once('-') {
        Some((id, at)) => Some((id.parse().ok()?, Some(at.parse().ok()?))),
        None => Some((stem.parse().ok()?, None)),
    }
}

/// Write one chat into `dir` (made when missing), whole or not at all: its key.
pub fn write(dir: &Path, task: &SavedTask, at: u64) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let key = key_for(task.id, at);
    let bytes = serde_json::to_vec(task).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".{key}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(format!("{key}.json"))).map_err(|e| e.to_string())?;
    Ok(key)
}

fn modified(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Read one archived chat (None = not one, or unreadable).
pub fn read_file(path: &Path) -> Option<Archived> {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let (_, at) = parse_key(stem)?;
    let bytes = std::fs::read(path).ok()?;
    let task: SavedTask = serde_json::from_slice(&bytes).ok()?;
    Some(Archived {
        key: stem.to_string(),
        at: at.or_else(|| modified(path)).unwrap_or(0),
        task,
    })
}

/// The archive's files as (key, when), without reading them.
fn listing(dir: &Path) -> Vec<(String, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_string();
            let (_, at) = parse_key(&stem)?;
            let at = at.or_else(|| modified(&path)).unwrap_or(0);
            Some((stem, at))
        })
        .collect()
}

/// Every chat in `dir`, newest first.
pub fn read_dir(dir: &Path) -> Vec<Archived> {
    let mut v: Vec<Archived> = listing(dir)
        .into_iter()
        .filter_map(|(key, _)| read_file(&dir.join(format!("{key}.json"))))
        .collect();
    sort(&mut v);
    v
}

fn sort(v: &mut [Archived]) {
    v.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.key.cmp(&a.key)));
}

/// Which of (key, when) go so that at most `max` stay: the oldest.
pub fn to_drop(entries: &[(String, u64)], max: usize) -> Vec<String> {
    let mut v: Vec<&(String, u64)> = entries.iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    v.into_iter().skip(max).map(|(k, _)| k.clone()).collect()
}

/// Delete the oldest files past `max`: how many went.
pub fn prune(dir: &Path, max: usize) -> usize {
    to_drop(&listing(dir), max)
        .into_iter()
        .filter(|k| std::fs::remove_file(dir.join(format!("{k}.json"))).is_ok())
        .count()
}

/// Whether a discarded chat is worth keeping: something was said in it.
fn worth_keeping(t: &SavedTask) -> bool {
    t.log
        .iter()
        .any(|l| matches!(l.role, Role::You | Role::Agent) && !l.text.trim().is_empty())
}

// ---------------------------------------------------------------------------
// The copy in memory
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Cache {
    /// What's on disk, newest first (None = not read yet).
    loaded: Option<Arc<Vec<Archived>>>,
    loading: bool,
    /// Discarded / deleted while it wasn't read yet (merged once it is).
    pending: Vec<Archived>,
    gone: Vec<String>,
    /// Goes up whenever the list changes (searches compare it).
    gen: u64,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

fn cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The archive, newest first, and its generation. The first call reads it on a thread (None
/// until it's there — a repaint follows); where nothing is kept (tests), only what this
/// session added.
pub fn entries(ctx: &egui::Context) -> (Option<Arc<Vec<Archived>>>, u64) {
    let mut c = cache();
    if let Some(v) = &c.loaded {
        return (Some(v.clone()), c.gen);
    }
    let Some(d) = dir() else {
        let mut v = std::mem::take(&mut c.pending);
        sort(&mut v);
        let v = Arc::new(v);
        c.loaded = Some(v.clone());
        c.gen += 1;
        return (Some(v), c.gen);
    };
    if !c.loading {
        c.loading = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            prune(&d, MAX);
            let mut v = read_dir(&d);
            let mut c = cache();
            for e in std::mem::take(&mut c.pending) {
                if !v.iter().any(|x| x.key == e.key) {
                    v.push(e);
                }
            }
            let gone = std::mem::take(&mut c.gone);
            v.retain(|e| !gone.contains(&e.key));
            sort(&mut v);
            v.truncate(MAX);
            c.loaded = Some(Arc::new(v));
            c.loading = false;
            c.gen += 1;
            ctx.request_repaint();
        });
    }
    (None, c.gen)
}

/// Put a chat into the copy in memory (or in line for it).
fn add(e: Archived) {
    let mut c = cache();
    match &c.loaded {
        Some(v) => {
            let mut v: Vec<Archived> = v.iter().filter(|x| x.key != e.key).cloned().collect();
            v.insert(0, e);
            v.truncate(MAX);
            c.loaded = Some(Arc::new(v));
            c.gen += 1;
        }
        None => c.pending.push(e),
    }
}

/// One archived chat (from the copy in memory).
pub fn get(key: &str) -> Option<Archived> {
    let c = cache();
    c.loaded
        .as_ref()
        .and_then(|v| v.iter().find(|e| e.key == key).cloned())
        .or_else(|| c.pending.iter().find(|e| e.key == key).cloned())
}

/// Delete a chat from the history (its file on a thread).
pub fn delete(key: &str) {
    {
        let mut c = cache();
        if let Some(v) = &c.loaded {
            let v: Vec<Archived> = v.iter().filter(|e| e.key != key).cloned().collect();
            c.loaded = Some(Arc::new(v));
        }
        c.pending.retain(|e| e.key != key);
        c.gone.push(key.to_string());
        c.gen += 1;
    }
    if let Some(d) = dir() {
        let file = d.join(format!("{key}.json"));
        std::thread::spawn(move || {
            let _ = std::fs::remove_file(file);
        });
    }
}

/// `Agents::remove`: the chat that's about to go is kept (written on a thread).
pub(super) fn keep(a: &Agents, id: u64) {
    let Some(d) = dir() else { return };
    // the same form FoxLayers saves its chats in (a rare action: cloning them all is fine)
    let Some(task) = a.saved().into_iter().find(|t| t.id == id) else {
        return;
    };
    if !worth_keeping(&task) {
        return;
    }
    let at = now();
    let e = Archived {
        key: key_for(task.id, at),
        at,
        task,
    };
    let task = e.task.clone();
    add(e);
    std::thread::spawn(move || {
        if let Err(err) = write(&d, &task, at) {
            eprintln!("chat archive: {err}");
        }
        prune(&d, MAX);
    });
}

/// Dev only (`FOXGIT_DEMO=…,chatsearch`): a made-up discarded chat of `repo`, in memory only
/// (nothing is written). Its key.
#[cfg(debug_assertions)]
pub fn demo_add(repo: &Path) -> String {
    let task: SavedTask = serde_json::from_value(serde_json::json!({
        "id": 9001, "kind": "Claude", "title": "Speed up the orders page",
        "repo": repo, "worktree": "/tmp/foxgit-demo-gone", "branch": "agent/speed-up-orders",
        "base": "main", "run_commands": true, "status": "Idle", "session": null,
        "model": "sonnet", "cost": 0.31,
        "log": [
            {"role": "You", "text": "The orders page takes 4 s to load on mobile — find out why and fix it."},
            {"role": "Tool", "text": "Read src/orders.rs"},
            {"role": "Tool", "text": "Run cargo test orders"},
            {"role": "Agent", "text": "Two things made it slow:\n\n1. **Every order loaded at once** — `list()` returned all 12,000 rows; it now pages them (50 a page).\n2. The totals were summed per row on the client.\n\nThe orders page loads in 0.6 s now. Tests pass."},
            {"role": "Info", "text": "Turn done · 2 files · 3:12 · $0.31"},
            {"role": "You", "text": "Nice — keep the old endpoint for the mobile app until it updates."},
            {"role": "Agent", "text": "Done: `GET /orders?all=1` still returns everything, marked deprecated."}
        ]
    }))
    .expect("demo chat");
    let at = now().saturating_sub(3 * 86_400);
    let key = key_for(task.id, at);
    add(Archived {
        key: key.clone(),
        at,
        task,
    });
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: u64, said: &str) -> SavedTask {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "Claude", "title": format!("chat {id}"), "repo": "/r/shop",
            "worktree": "/w", "branch": "agent/x", "base": "main", "run_commands": true,
            "status": "Idle", "session": null,
            "log": [{"role": "You", "text": said}, {"role": "Agent", "text": "ok"}]
        }))
        .unwrap()
    }

    #[test]
    fn keys_carry_the_time() {
        assert_eq!(key_for(7, 1700000000), "7-1700000000");
        assert_eq!(parse_key("7-1700000000"), Some((7, Some(1700000000))));
        assert_eq!(parse_key("12"), Some((12, None)));
        assert_eq!(parse_key("x-1"), None);
        assert_eq!(parse_key("7-y"), None);
        assert_eq!(parse_key(".7-1.tmp"), None);
    }

    #[test]
    fn pruning_drops_the_oldest() {
        let v: Vec<(String, u64)> = (0..7)
            .map(|i| (format!("{i}-{}", 100 + i), 100 + i))
            .collect();
        let mut gone = to_drop(&v, 5);
        gone.sort();
        assert_eq!(gone, vec!["0-100".to_string(), "1-101".to_string()]);
        assert!(to_drop(&v, 7).is_empty());
        assert_eq!(to_drop(&v, 0).len(), 7);
    }

    #[test]
    fn written_chats_read_back_newest_first_and_prune() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("chat-archive");
        for (id, at) in [(1, 100), (2, 300), (3, 200)] {
            write(&d, &task(id, &format!("message {id}")), at).unwrap();
        }
        // the same id again later (ids are used again after a restart): both kept
        write(&d, &task(1, "a later chat 1"), 400).unwrap();
        // not chats: skipped
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        std::fs::write(d.join("9-500.json"), "{ broken").unwrap();
        let v = read_dir(&d);
        assert_eq!(
            v.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            vec!["1-400", "2-300", "3-200", "1-100"]
        );
        assert_eq!(v[0].log()[0].text, "a later chat 1");
        assert_eq!(v[1].title(), "chat 2");
        assert_eq!(v[1].project(), "shop");
        assert_eq!(v[1].at, 300);
        assert!(!d.join(".1-400.tmp").exists(), "no temporary file left");
        // at most 2: the two oldest chats go (the broken file is no chat but counts by name)
        assert_eq!(prune(&d, 3), 2);
        let v = read_dir(&d);
        assert_eq!(
            v.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            vec!["1-400", "2-300"]
        );
    }

    #[test]
    fn archived_chats_from_older_versions_load() {
        let tmp = tempfile::tempdir().unwrap();
        // a chat saved by an early version: few fields, lines without `meta`; the name
        // without a time (the file's time is used)
        let old = serde_json::json!({
            "id": 5, "kind": "Codex", "title": "old one", "repo": "/r/api", "worktree": "/w",
            "branch": "agent/old", "base": "main", "run_commands": false, "status": "Merged",
            "session": null, "log": [{"role": "You", "text": "hello"}]
        });
        let f = tmp.path().join("5.json");
        std::fs::write(&f, serde_json::to_vec(&old).unwrap()).unwrap();
        let e = read_file(&f).expect("old shape loads");
        assert_eq!(e.title(), "old one");
        assert_eq!(e.kind(), AgentKind::Codex);
        assert!(e.at > 0, "the file's time");
        assert!(e.task.steps.is_empty() && e.task.clickup.is_empty());
        // a newer one with unknown fields loads too
        let newer = serde_json::json!({
            "id": 6, "kind": "Claude", "title": "t", "repo": "/r", "worktree": "/w",
            "branch": "b", "base": "main", "run_commands": true, "status": "Idle",
            "session": null, "some_future_field": [1, 2]
        });
        let f = tmp.path().join("6-10.json");
        std::fs::write(&f, serde_json::to_vec(&newer).unwrap()).unwrap();
        assert_eq!(read_file(&f).unwrap().at, 10);
    }

    #[test]
    fn only_chats_where_something_was_said_are_kept() {
        assert!(worth_keeping(&task(1, "hi")));
        let empty: SavedTask = serde_json::from_value(serde_json::json!({
            "id": 2, "kind": "Claude", "title": "New chat", "repo": "/r", "worktree": "/w",
            "branch": "b", "base": "main", "run_commands": true, "status": "Idle",
            "session": null, "log": [{"role": "Info", "text": "Copied .env"}]
        }))
        .unwrap();
        assert!(!worth_keeping(&empty));
    }

    #[test]
    fn nothing_is_written_in_tests() {
        assert!(dir().is_none());
    }
}
