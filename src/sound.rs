//! Notification sounds (Settings → Notifications): one sound per kind of event — an agent needs
//! you, new work came in (ClickUp's watched Lists, GitHub review requests), an agent finished, CI
//! finished — picked from the system's own sounds or a file of your own, and played by the
//! system's player on a thread (macOS `afplay`, Windows PowerShell's MediaPlayer, Linux
//! `paplay` / `pw-play` / `aplay`), so no audio library. `Sounds` = the prefs + what's due this
//! frame: `agent_events` turns the chats' group changes into events (pure, tested), `queue` adds
//! the others, `flush` plays the most urgent one, at most one every `GAP`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::agents::overview::{Group, Ws};

/// No two sounds closer than this (several chats finishing at once ring once).
const GAP: Duration = Duration::from_millis(1500);
/// A file of your own plays for at most this long.
const MAX_SECS: u32 = 10;
/// File types the players take.
const EXTS: &[&str] = &[
    "aiff", "aif", "wav", "caf", "m4a", "mp3", "oga", "ogg", "flac",
];

/// What happened. The order is how urgent: when several come at once, the first one rings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Event {
    NeedsYou,
    NewWork,
    Finished,
    Ci,
}

impl Event {
    pub const ALL: [Event; 4] = [Event::Finished, Event::NeedsYou, Event::NewWork, Event::Ci];

    pub fn label(self) -> &'static str {
        match self {
            Event::NeedsYou => "An agent needs you",
            Event::NewWork => "New work came in",
            Event::Finished => "An agent finished",
            Event::Ci => "CI finished",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Event::NeedsYou => {
                "It asks a question or for a permission, or it stopped with an error"
            }
            Event::NewWork => {
                "A task in a watched ClickUp List is new, reopened or newly yours, or someone \
                 asked for your review on GitHub"
            }
            Event::Finished => {
                "A turn ended: ready for review, or it answered and waits for your reply"
            }
            Event::Ci => "The checks of a branch you pushed passed or failed",
        }
    }

    /// The system sounds "Default" tries, in order (macOS · Windows · Linux names).
    fn preferred(self) -> &'static [&'static str] {
        match self {
            Event::NeedsYou => &["Sosumi", "Windows Exclamation", "dialog-warning", "bell"],
            Event::NewWork => &[
                "Hero",
                "Windows Notify Email",
                "message-new-instant",
                "message",
            ],
            Event::Finished => &["Glass", "Windows Notify System Generic", "complete"],
            Event::Ci => &["Pop", "Windows Notify Calendar", "dialog-information"],
        }
    }
}

/// The sound of one event.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum Sound {
    /// FoxLayers' pick for the event among the system's sounds.
    #[default]
    Default,
    Off,
    /// A system sound by name (its file name without the extension).
    System(String),
    /// A sound file of your own.
    File(PathBuf),
}

/// Settings → Notifications (`Saved::sounds`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub on: bool,
    /// 0 … 1.
    pub volume: f32,
    /// Also while FoxLayers is the window in front (off = only from the background or the menu
    /// bar).
    pub in_front: bool,
    pub needs_you: Sound,
    pub new_work: Sound,
    pub finished: Sound,
    pub ci: Sound,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            on: true,
            volume: 0.7,
            in_front: true,
            needs_you: Sound::Default,
            new_work: Sound::Default,
            finished: Sound::Default,
            ci: Sound::Off,
        }
    }
}

impl Prefs {
    pub fn sound(&self, e: Event) -> &Sound {
        match e {
            Event::NeedsYou => &self.needs_you,
            Event::NewWork => &self.new_work,
            Event::Finished => &self.finished,
            Event::Ci => &self.ci,
        }
    }

    pub fn sound_mut(&mut self, e: Event) -> &mut Sound {
        match e {
            Event::NeedsYou => &mut self.needs_you,
            Event::NewWork => &mut self.new_work,
            Event::Finished => &mut self.finished,
            Event::Ci => &mut self.ci,
        }
    }
}

/// A sound file found on the system.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub path: PathBuf,
}

/// The system's sounds (read once): macOS' alert sounds + ~/Library/Sounds, Windows' Media
/// folder, Linux' freedesktop theme.
pub fn system_sounds() -> &'static [Named] {
    static LIST: OnceLock<Vec<Named>> = OnceLock::new();
    LIST.get_or_init(|| scan(&sound_dirs()))
}

fn sound_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        let mut v = vec![
            PathBuf::from("/System/Library/Sounds"),
            PathBuf::from("/Library/Sounds"),
        ];
        v.extend(home.map(|h| h.join("Library/Sounds")));
        v
    } else if cfg!(windows) {
        let win = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        vec![win.join("Media")]
    } else {
        let mut v = vec![PathBuf::from("/usr/share/sounds/freedesktop/stereo")];
        v.extend(home.map(|h| h.join(".local/share/sounds")));
        v
    }
}

/// Sound files in these folders (not their subfolders), by name; the first folder wins a name.
fn scan(dirs: &[PathBuf]) -> Vec<Named> {
    let mut out: Vec<Named> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        let mut here: Vec<Named> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && is_sound(p))
            .filter_map(|p| {
                let name = p.file_stem()?.to_str()?.to_string();
                Some(Named { name, path: p })
            })
            .collect();
        here.sort_by_key(|n| n.name.to_lowercase());
        for n in here {
            if !out.iter().any(|o| o.name == n.name) {
                out.push(n);
            }
        }
    }
    out
}

/// A file the players can take (by its extension).
pub fn is_sound(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTS.contains(&e.to_lowercase().as_str()))
}

/// The extensions for a file picker.
pub fn extensions() -> &'static [&'static str] {
    EXTS
}

/// What "Default" plays for `e`: its first preferred sound that's there, else the first one.
pub fn default_of(e: Event, have: &[Named]) -> Option<&Named> {
    e.preferred()
        .iter()
        .find_map(|p| have.iter().find(|n| n.name.eq_ignore_ascii_case(p)))
        .or_else(|| have.first())
}

/// The file a choice plays (None = nothing: off, or a sound / file that isn't there).
pub fn resolve(s: &Sound, e: Event, have: &[Named]) -> Option<PathBuf> {
    match s {
        Sound::Default => default_of(e, have).map(|n| n.path.clone()),
        Sound::Off => None,
        Sound::System(name) => have
            .iter()
            .find(|n| n.name == *name)
            .map(|n| n.path.clone()),
        Sound::File(p) => p.is_file().then(|| p.clone()),
    }
}

/// How a choice reads in its picker.
pub fn label(s: &Sound, e: Event, have: &[Named]) -> String {
    match s {
        Sound::Default => match default_of(e, have) {
            Some(n) => format!("Default ({})", n.name),
            None => "Default (none here)".into(),
        },
        Sound::Off => "None".into(),
        Sound::System(name) if have.iter().any(|n| n.name == *name) => name.clone(),
        Sound::System(name) => format!("{name} (missing)"),
        Sound::File(p) => {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
            if p.is_file() {
                name
            } else {
                format!("{name} (missing)")
            }
        }
    }
}

/// Play a file on a thread with the system's player (nothing happens when there's none).
pub fn play(path: &Path, volume: f32) {
    if muted() {
        return;
    }
    let (path, volume) = (path.to_path_buf(), volume.clamp(0.0, 1.0));
    std::thread::spawn(move || {
        for mut c in commands(&path, volume) {
            match c.stdout(Stdio::null()).stderr(Stdio::null()).status() {
                Ok(s) if s.success() => return,
                // not there / can't take this file: try the next player
                _ => continue,
            }
        }
    });
}

/// The player command lines to try, in order.
fn commands(path: &Path, volume: f32) -> Vec<Command> {
    let p = path.to_string_lossy().to_string();
    if cfg!(target_os = "macos") {
        let mut c = Command::new("afplay");
        c.args([
            "-v",
            &format!("{volume:.2}"),
            "-t",
            &MAX_SECS.to_string(),
            &p,
        ]);
        vec![c]
    } else if cfg!(windows) {
        // MediaPlayer plays wav and mp3 with a volume; the script waits for the sound to end
        let q = p.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName PresentationCore; \
             $p = New-Object System.Windows.Media.MediaPlayer; \
             $p.Open([uri]'{q}'); $p.Volume = {volume:.2}; $p.Play(); \
             $n = 0; while (-not $p.NaturalDuration.HasTimeSpan -and $n -lt 30) {{ Start-Sleep -Milliseconds 100; $n++ }}; \
             if ($p.NaturalDuration.HasTimeSpan) {{ Start-Sleep -Milliseconds ([int][Math]::Min({max}, $p.NaturalDuration.TimeSpan.TotalMilliseconds)) }} else {{ Start-Sleep -Seconds 3 }}",
            max = MAX_SECS * 1000
        );
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        vec![c]
    } else {
        let mut pa = Command::new("paplay");
        pa.arg(format!("--volume={}", (volume * 65536.0) as u32))
            .arg(&p);
        let mut pw = Command::new("pw-play");
        pw.arg(format!("--volume={volume:.2}")).arg(&p);
        let mut a = Command::new("aplay");
        a.args(["-q", &p]);
        vec![pa, pw, a]
    }
}

/// Tests and scripted screenshots never make a sound.
fn muted() -> bool {
    cfg!(test) || std::env::var_os("FOXGIT_SHOT").is_some()
}

/// Chat groups → events. A chat that starts asking or fails = `NeedsYou`; one that was working
/// and isn't any more (ready, idle, answered, merged) = `Finished`. The first sight of a chat
/// (at start, a new chat) says nothing; chats that are gone are forgotten.
pub fn agent_events(seen: &mut HashMap<u64, (Group, bool)>, now: &[Ws]) -> Vec<Event> {
    let mut out = Vec::new();
    for w in now {
        let cur = (w.group, w.group == Group::NeedsYou && w.asks);
        let Some(prev) = seen.insert(w.id, cur) else {
            continue;
        };
        if prev == cur {
            continue;
        }
        if cur.1 && !prev.1 {
            out.push(Event::NeedsYou);
        } else if prev.0 == Group::Working && cur.0 != Group::Working {
            out.push(Event::Finished);
        }
    }
    seen.retain(|id, _| now.iter().any(|w| w.id == *id));
    out
}

/// The prefs + the sounds due this frame.
#[derive(Default)]
pub struct Sounds {
    pub prefs: Prefs,
    seen: HashMap<u64, (Group, bool)>,
    due: Vec<Event>,
    last: Option<Instant>,
}

impl Sounds {
    pub fn new(prefs: Prefs) -> Self {
        Sounds {
            prefs,
            ..Default::default()
        }
    }

    pub fn queue(&mut self, e: Event) {
        self.due.push(e);
    }

    /// Forget what was about to ring (Quiet on the floating status panel).
    pub fn silence(&mut self) {
        self.due.clear();
    }

    /// Look at the chats (every frame).
    pub fn agents(&mut self, ws: &[Ws]) {
        let ev = agent_events(&mut self.seen, ws);
        self.due.extend(ev);
    }

    /// Play the most urgent sound due — unless sounds are off, FoxLayers is in front and they
    /// shouldn't ring then, or one just rang.
    pub fn flush(&mut self, focused: bool) {
        if self.due.is_empty() {
            return;
        }
        let due = std::mem::take(&mut self.due);
        if !self.prefs.on || (focused && !self.prefs.in_front) {
            return;
        }
        if self.last.is_some_and(|t| t.elapsed() < GAP) {
            return;
        }
        let have = system_sounds();
        let Some(path) = pick(&due, &self.prefs, have) else {
            return;
        };
        play(&path, self.prefs.volume);
        self.last = Some(Instant::now());
    }

    /// Play an event's sound now (Settings' ▶, a pick in its list).
    pub fn preview(&self, e: Event) {
        if let Some(path) = resolve(self.prefs.sound(e), e, system_sounds()) {
            play(&path, self.prefs.volume);
        }
    }
}

/// The file to play for the events due: the most urgent one that has a sound.
fn pick(due: &[Event], prefs: &Prefs, have: &[Named]) -> Option<PathBuf> {
    let mut due = due.to_vec();
    due.sort();
    due.dedup();
    due.into_iter()
        .find_map(|e| resolve(prefs.sound(e), e, have))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn ws(id: u64, group: Group, asks: bool) -> Ws {
        Ws {
            id,
            repo: PathBuf::from("/r/shop"),
            title: format!("chat {id}"),
            said: String::new(),
            branch: String::new(),
            base: "main".into(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: String::new(),
            asks,
            secs: None,
            step: None,
            files: 0,
            commits: 0,
            cost: 0.0,
            terminal: false,
            queued: 0,
            can_merge: false,
            bg: 0,
            since: None,
        }
    }

    #[test]
    fn chats_ring_when_they_finish_or_start_asking() {
        let mut seen = HashMap::new();
        // first sight: nothing, whatever the state
        let start = [ws(1, Group::Working, false), ws(2, Group::NeedsYou, true)];
        assert!(agent_events(&mut seen, &start).is_empty());
        // nothing changed: nothing
        assert!(agent_events(&mut seen, &start).is_empty());
        // 1 finished with changes
        let now = [ws(1, Group::Ready, false), ws(2, Group::NeedsYou, true)];
        assert_eq!(agent_events(&mut seen, &now), [Event::Finished]);
        // 1 works again and answers (no changes): finished too
        agent_events(&mut seen, &[ws(1, Group::Working, false)]);
        assert_eq!(
            agent_events(&mut seen, &[ws(1, Group::NeedsYou, false)]),
            [Event::Finished]
        );
        // 2 was forgotten (gone above); a new chat 3 working → asks for a permission
        agent_events(&mut seen, &[ws(3, Group::Working, false)]);
        assert_eq!(
            agent_events(&mut seen, &[ws(3, Group::NeedsYou, true)]),
            [Event::NeedsYou]
        );
        // answered after the permission: it was asking, not working — nothing
        assert!(agent_events(&mut seen, &[ws(3, Group::NeedsYou, false)]).is_empty());
        // a ready chat that's merged: nothing
        let mut seen = HashMap::new();
        agent_events(&mut seen, &[ws(4, Group::Ready, false)]);
        assert!(agent_events(&mut seen, &[ws(4, Group::Done, false)]).is_empty());
        // a running turn that stops with an error: needs you, not finished
        agent_events(&mut seen, &[ws(5, Group::Working, false)]);
        assert_eq!(
            agent_events(&mut seen, &[ws(5, Group::NeedsYou, true)]),
            [Event::NeedsYou]
        );
    }

    fn named(names: &[&str]) -> Vec<Named> {
        names
            .iter()
            .map(|n| Named {
                name: n.to_string(),
                path: PathBuf::from(format!("/s/{n}.aiff")),
            })
            .collect()
    }

    #[test]
    fn choices_resolve_to_files() {
        let have = named(&["Basso", "Glass", "Hero", "Sosumi"]);
        assert_eq!(default_of(Event::Finished, &have).unwrap().name, "Glass");
        assert_eq!(default_of(Event::NewWork, &have).unwrap().name, "Hero");
        // nothing preferred there: the first sound
        assert_eq!(default_of(Event::Ci, &have).unwrap().name, "Basso");
        assert!(default_of(Event::Ci, &[]).is_none());
        assert_eq!(
            resolve(&Sound::System("Hero".into()), Event::Finished, &have),
            Some(PathBuf::from("/s/Hero.aiff"))
        );
        assert_eq!(
            resolve(&Sound::System("Gone".into()), Event::Finished, &have),
            None
        );
        assert_eq!(resolve(&Sound::Off, Event::Finished, &have), None);
        assert_eq!(
            resolve(&Sound::File("/no/such.wav".into()), Event::Finished, &have),
            None
        );
        assert_eq!(
            label(&Sound::Default, Event::Finished, &have),
            "Default (Glass)"
        );
        assert_eq!(label(&Sound::Off, Event::Finished, &have), "None");
        assert_eq!(
            label(&Sound::System("Gone".into()), Event::Ci, &have),
            "Gone (missing)"
        );
        // several at once: the most urgent with a sound rings; one turned off is skipped
        let prefs = Prefs {
            needs_you: Sound::Off,
            ..Default::default()
        };
        assert_eq!(
            pick(
                &[Event::Finished, Event::NeedsYou, Event::NewWork],
                &prefs,
                &have
            ),
            Some(PathBuf::from("/s/Hero.aiff"))
        );
        assert_eq!(
            pick(&[Event::Ci], &prefs, &have),
            None,
            "CI is off by default"
        );
    }

    #[test]
    fn sound_files_are_found_by_name() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for f in ["Glass.aiff", "Pop.AIFF", "notes.txt", "Tink.wav"] {
            std::fs::write(a.path().join(f), b"x").unwrap();
        }
        std::fs::create_dir(a.path().join("sub.wav")).unwrap();
        // the same name in a later folder doesn't replace the first
        std::fs::write(b.path().join("Glass.mp3"), b"x").unwrap();
        std::fs::write(b.path().join("mine.m4a"), b"x").unwrap();
        let found = scan(&[a.path().into(), b.path().into(), "/no/such/dir".into()]);
        let names: Vec<&str> = found.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Glass", "Pop", "Tink", "mine"]);
        assert_eq!(found[0].path, a.path().join("Glass.aiff"));
    }

    #[test]
    fn prefs_from_older_saves_and_partial_ones_load() {
        let p: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p, Prefs::default());
        assert!(p.on && p.in_front && p.ci == Sound::Off);
        let p: Prefs =
            serde_json::from_str(r#"{"finished":{"System":"Hero"},"volume":0.3}"#).unwrap();
        assert_eq!(p.finished, Sound::System("Hero".into()));
        assert_eq!(p.needs_you, Sound::Default);
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }
}
