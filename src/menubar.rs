//! The macOS menu bar: FoxLayers keeps running when its window is closed (agents keep working),
//! with a wolf in the menu bar that shows how things are — asleep (nothing going on), running
//! (an agent works), howling (one needs you), sitting and wagging (work is ready for review) —
//! and a menu with the chats, Open FoxLayers, the "keep running" switch and Quit.
//!
//! `mood` / `frame_at` / `menu_lines` are pure (tested everywhere); the status item itself
//! (`tray-icon`) and the window / Dock handling are macOS only — elsewhere `MenuBar` does
//! nothing and closing the window quits as before. The frames are template images
//! (assets/menubar/*.png, rendered from the SVGs by scripts/make-menubar-icons.sh): only their
//! alpha counts, macOS tints them for a light or dark menu bar.

// the pure parts only run on macOS (and in tests everywhere)
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::agents::overview::{Group, Ws};
use eframe::egui;
use std::path::PathBuf;

/// How the wolf feels: what all chats together are doing (the most urgent wins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood {
    /// Nothing going on: asleep.
    Idle,
    /// An agent works: running.
    Working,
    /// A chat needs you (asks, failed, answered): howling.
    NeedsYou,
    /// Work is ready for review: sitting, wagging its tail.
    Ready,
}

pub fn mood(ws: &[Ws]) -> Mood {
    let has = |g: Group| ws.iter().any(|w| w.group == g);
    if has(Group::NeedsYou) {
        Mood::NeedsYou
    } else if has(Group::Working) {
        Mood::Working
    } else if has(Group::Ready) {
        Mood::Ready
    } else {
        Mood::Idle
    }
}

/// The frames of a mood (names of assets/menubar/*.png) and how long each shows (seconds).
pub fn frames(m: Mood) -> (&'static [&'static str], f64) {
    match m {
        Mood::Idle => (&["sleep1", "sleep2"], 1.4),
        Mood::Working => (&["run1", "run2", "run3", "run4"], 0.13),
        Mood::NeedsYou => (&["howl1", "howl2"], 0.5),
        Mood::Ready => (&["sit1", "sit2"], 0.7),
    }
}

/// The frame shown at `time` (seconds) and how long until the next one.
pub fn frame_at(m: Mood, time: f64) -> (&'static str, f64) {
    let (names, each) = frames(m);
    let step = (time / each).floor();
    let i = (step as usize) % names.len();
    (names[i], (step + 1.0) * each - time)
}

/// The menu's chat lines, most urgent first (≤ 8): "! Fix login — shop-api · asks: …".
pub fn menu_lines(ws: &[Ws]) -> Vec<(PathBuf, u64, String)> {
    let rank = |g: Group| match g {
        Group::NeedsYou => 0,
        Group::Working => 1,
        Group::Ready => 2,
        _ => 3,
    };
    let mut live: Vec<&Ws> = ws.iter().filter(|w| rank(w.group) < 3).collect();
    live.sort_by_key(|w| rank(w.group));
    live.iter()
        .take(8)
        .map(|w| {
            let project = w
                .repo
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mark = match w.group {
                Group::NeedsYou => "!",
                Group::Working => "●",
                _ => "✓",
            };
            let mut title: String = w.title.chars().take(48).collect();
            if w.title.chars().count() > 48 {
                title.push('…');
            }
            let what = crate::nav::model::chat_meta(w);
            (
                w.repo.clone(),
                w.id,
                format!("{mark}  {title} — {project} · {what}"),
            )
        })
        .collect()
}

/// The tooltip / first menu line: "2 working · 1 needs you".
pub fn summary(ws: &[Ws]) -> String {
    let n = |g: Group| ws.iter().filter(|w| w.group == g).count();
    let mut parts = Vec::new();
    if n(Group::Working) > 0 {
        parts.push(format!("{} working", n(Group::Working)));
    }
    if n(Group::NeedsYou) > 0 {
        parts.push(format!("{} needs you", n(Group::NeedsYou)));
    }
    if n(Group::Ready) > 0 {
        parts.push(format!("{} ready for review", n(Group::Ready)));
    }
    if parts.is_empty() {
        "No agent is working".into()
    } else {
        parts.join(" · ")
    }
}

/// What the menu asked for.
#[derive(Debug, PartialEq)]
pub enum Event {
    Open,
    OpenChat(PathBuf, u64),
    KeepRunning(bool),
    Quit,
    /// The wolf was clicked (left button): the quick panel under it — the icon's bottom centre,
    /// in points. The right button keeps the plain menu.
    Popover(egui::Pos2),
}

pub use imp::MenuBar;

/// FoxLayers was opened again — from Finder, Spotlight, Launchpad, the Dock or `open`, while it
/// runs (macOS's "reopen" Apple event, `reopen::install`). This one doesn't depend on FoxLayers
/// becoming the active app: after a click on the floating status it already is, and opening it
/// again did nothing.
#[cfg(target_os = "macos")]
static REOPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
mod reopen {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{define_class, msg_send, sel, AnyThread};
    use objc2_foundation::NSAppleEventManager;

    define_class!(
        // SAFETY: NSObject has no subclassing requirements; `Reopen` has no Drop.
        #[unsafe(super(NSObject))]
        #[name = "FoxLayersReopenHandler"]
        struct Reopen;

        impl Reopen {
            /// `kAEReopenApplication`: show the window (`MenuBar::tick`).
            #[unsafe(method(handleReopen:withReplyEvent:))]
            fn handle(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
                super::REOPENED.store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(ctx) = crate::instance::CTX.get() {
                    ctx.request_repaint();
                }
            }
        }
    );

    /// Once, on the main thread (the handler is kept for the whole run).
    pub fn install() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(install_now);
    }

    fn install_now() {
        let this = Reopen::alloc().set_ivars(());
        // SAFETY: NSObject's designated initializer on a freshly allocated object
        let h: Retained<Reopen> = unsafe { msg_send![super(this), init] };
        let m = NSAppleEventManager::sharedAppleEventManager();
        // SAFETY: the handler has `handleReopen:withReplyEvent:`; the class / id are
        // FourCharCodes ('aevt' / 'rapp' = kCoreEventClass / kAEReopenApplication)
        unsafe {
            let _: () = msg_send![
                &*m,
                setEventHandler: &*h,
                andSelector: sel!(handleReopen:withReplyEvent:),
                forEventClass: u32::from_be_bytes(*b"aevt"),
                andEventID: u32::from_be_bytes(*b"rapp")
            ];
        }
        std::mem::forget(h);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::sync::mpsc::{channel, Receiver};
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    #[derive(Default)]
    pub struct MenuBar {
        tray: Option<TrayIcon>,
        /// Couldn't make the status item: closing the window quits.
        failed: bool,
        icons: HashMap<&'static str, Icon>,
        shown: &'static str,
        /// The menu's text and switch as built (rebuilt when they change).
        built: Option<(Vec<String>, bool)>,
        /// Menu item ids → what they do.
        ids: Vec<(tray_icon::menu::MenuId, Event)>,
        events: Option<Receiver<MenuEvent>>,
        clicks: Option<Receiver<TrayIconEvent>>,
        /// The window is hidden in the menu bar.
        pub hidden: bool,
        /// ⌘Q is ours (`trap_quit`).
        quit_trapped: bool,
    }

    fn png(name: &str) -> Option<&'static [u8]> {
        Some(match name {
            "sleep1" => include_bytes!("../assets/menubar/sleep1.png"),
            "sleep2" => include_bytes!("../assets/menubar/sleep2.png"),
            "run1" => include_bytes!("../assets/menubar/run1.png"),
            "run2" => include_bytes!("../assets/menubar/run2.png"),
            "run3" => include_bytes!("../assets/menubar/run3.png"),
            "run4" => include_bytes!("../assets/menubar/run4.png"),
            "howl1" => include_bytes!("../assets/menubar/howl1.png"),
            "howl2" => include_bytes!("../assets/menubar/howl2.png"),
            "sit1" => include_bytes!("../assets/menubar/sit1.png"),
            "sit2" => include_bytes!("../assets/menubar/sit2.png"),
            _ => return None,
        })
    }

    fn icon(name: &str) -> Option<Icon> {
        let img = image::load_from_memory(png(name)?).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Icon::from_rgba(img.into_raw(), w, h).ok()
    }

    fn app() -> Option<objc2::rc::Retained<objc2_app_kit::NSApplication>> {
        let mtm = objc2::MainThreadMarker::new()?;
        Some(objc2_app_kit::NSApplication::sharedApplication(mtm))
    }

    // ⌘Q: the app menu's Quit (key "q") asks this instead of ending FoxLayers at once, so the
    // app can keep running in the menu bar like a closed window does (`take_quit`).
    static QUIT_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static QUIT_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

    objc2::define_class!(
        // SAFETY: NSObject has no subclassing requirements; `QuitTrap` has no Drop.
        #[unsafe(super(objc2::runtime::NSObject))]
        #[thread_kind = objc2::MainThreadOnly]
        struct QuitTrap;

        impl QuitTrap {
            #[unsafe(method(quitPressed:))]
            fn quit_pressed(&self, _sender: Option<&objc2::runtime::AnyObject>) {
                QUIT_ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(ctx) = QUIT_CTX.get() {
                    ctx.request_repaint();
                }
            }
        }
    );

    /// Point every ⌘Q item of the app's menu at the trap; false = no menu yet (try again later).
    fn trap_quit(ctx: &egui::Context) -> bool {
        use objc2::{msg_send, sel, MainThreadOnly};
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return false;
        };
        let Some(menu) = objc2_app_kit::NSApplication::sharedApplication(mtm).mainMenu() else {
            return false;
        };
        let _ = QUIT_CTX.set(ctx.clone());
        let trap: objc2::rc::Retained<QuitTrap> =
            // SAFETY: NSObject's designated initializer on a freshly allocated object
            unsafe { msg_send![QuitTrap::alloc(mtm), init] };
        let mut found = false;
        for top in menu.itemArray().iter() {
            let Some(sub) = top.submenu() else { continue };
            for item in sub.itemArray().iter() {
                if item.keyEquivalent().to_string() == "q" {
                    // SAFETY: the trap lives for the whole run (forgotten below) and answers
                    // `quitPressed:`
                    unsafe {
                        item.setTarget(Some(&trap));
                        item.setAction(Some(sel!(quitPressed:)));
                    }
                    found = true;
                }
            }
        }
        if found {
            std::mem::forget(trap);
        }
        found
    }

    impl MenuBar {
        /// The status item is there: closing the window can leave FoxLayers running.
        pub fn available(&self) -> bool {
            self.tray.is_some()
        }

        /// ⌘Q was pressed (the app menu's Quit) since last asked — the app decides: into the
        /// menu bar, or quit.
        pub fn take_quit(&mut self, ctx: &egui::Context) -> bool {
            if !self.quit_trapped {
                self.quit_trapped = trap_quit(ctx);
            }
            QUIT_ASKED.swap(false, std::sync::atomic::Ordering::Relaxed)
        }

        /// Every frame (also while hidden, from `App::logic`): the wolf's frame, the menu, and
        /// what was clicked. Asks for the next tick itself.
        /// `scale` = pixels per point (the icon's position comes in pixels).
        pub fn tick(
            &mut self,
            ctx: &egui::Context,
            ws: &[Ws],
            keep: bool,
            scale: f32,
        ) -> Vec<Event> {
            if self.failed {
                return Vec::new();
            }
            if self.tray.is_none() {
                self.create(ctx);
                if self.tray.is_none() {
                    return Vec::new();
                }
            }
            // a clock that runs while the window is hidden too (egui's time stands still then)
            let now = crate::floating::clock();
            let (name, wait) = frame_at(mood(ws), now);
            if name != self.shown {
                let ic = match self.icons.get(name) {
                    Some(i) => Some(i.clone()),
                    None => icon(name).inspect(|i| {
                        self.icons.insert(name, i.clone());
                    }),
                };
                if let (Some(t), Some(ic)) = (&self.tray, ic) {
                    let _ = t.set_icon_templated(Some(ic));
                    t.set_tooltip(Some(format!("FoxLayers — {}", summary(ws))))
                        .ok();
                }
                self.shown = name;
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.05)));
            self.rebuild(ws, keep);
            // opened again from Finder / Spotlight / Launchpad / the Dock: macOS's reopen event
            // (not "FoxLayers became the active app" — a click on the floating status or its
            // panel does that too, and then opening it again did nothing)
            let mut out = Vec::new();
            if super::REOPENED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                out.push(Event::Open);
            }
            if let Some(rx) = &self.events {
                while let Ok(e) = rx.try_recv() {
                    if let Some((_, ev)) = self.ids.iter().find(|(id, _)| *id == e.id) {
                        out.push(match ev {
                            Event::Open => Event::Open,
                            Event::OpenChat(r, id) => Event::OpenChat(r.clone(), *id),
                            Event::KeepRunning(_) => Event::KeepRunning(!keep),
                            Event::Quit => Event::Quit,
                            Event::Popover(p) => Event::Popover(*p),
                        });
                    }
                }
            }
            if let Some(rx) = &self.clicks {
                while let Ok(e) = rx.try_recv() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = e
                    {
                        let s = f64::from(scale.max(0.5));
                        out.push(Event::Popover(egui::pos2(
                            ((rect.position.x + f64::from(rect.size.width) / 2.0) / s) as f32,
                            ((rect.position.y + f64::from(rect.size.height)) / s) as f32,
                        )));
                    }
                }
            }
            out
        }

        /// Bring FoxLayers in front for the quick panel (keeps it out of the Dock when hidden).
        pub fn activate(&self) {
            if let Some(a) = app() {
                #[allow(deprecated)]
                a.activateIgnoringOtherApps(true);
            }
        }

        fn create(&mut self, ctx: &egui::Context) {
            super::reopen::install();
            let Some(first) = icon("sleep1") else {
                self.failed = true;
                return;
            };
            let (tx, rx) = channel();
            let tx = std::sync::Mutex::new(tx);
            let c = ctx.clone();
            // a click wakes the app at once (it may be hidden, ticking slowly)
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                if let Ok(tx) = tx.lock() {
                    let _ = tx.send(e);
                }
                c.request_repaint();
            })));
            self.events = Some(rx);
            // a left click opens the quick panel (the right one, the menu)
            let (ctx2, (ctx_tx, crx)) = (ctx.clone(), channel());
            let ctx_tx = std::sync::Mutex::new(ctx_tx);
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let Ok(tx) = ctx_tx.lock() {
                    let _ = tx.send(e);
                }
                ctx2.request_repaint();
            }));
            self.clicks = Some(crx);
            match TrayIconBuilder::new()
                .with_icon_templated(first)
                .with_tooltip("FoxLayers")
                .with_menu_on_left_click(false)
                .build()
            {
                Ok(t) => self.tray = Some(t),
                Err(_) => self.failed = true,
            }
        }

        fn rebuild(&mut self, ws: &[Ws], keep: bool) {
            let lines = menu_lines(ws);
            let mut text: Vec<String> = vec![summary(ws)];
            text.extend(lines.iter().map(|l| l.2.clone()));
            if self.built.as_ref() == Some(&(text.clone(), keep)) {
                return;
            }
            let Some(tray) = &self.tray else {
                return;
            };
            let menu = Menu::new();
            let mut ids = Vec::new();
            let open = MenuItem::new("Open FoxLayers", true, None);
            ids.push((open.id().clone(), Event::Open));
            let _ = menu.append(&open);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&MenuItem::new(&text[0], false, None));
            for (repo, id, line) in &lines {
                let item = MenuItem::new(line, true, None);
                ids.push((item.id().clone(), Event::OpenChat(repo.clone(), *id)));
                let _ = menu.append(&item);
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
            let keep_item =
                CheckMenuItem::new("Keep running when the window closes", true, keep, None);
            ids.push((keep_item.id().clone(), Event::KeepRunning(keep)));
            let _ = menu.append(&keep_item);
            let quit = MenuItem::new("Quit FoxLayers", true, None);
            ids.push((quit.id().clone(), Event::Quit));
            let _ = menu.append(&quit);
            tray.set_menu(Some(Box::new(menu)));
            self.ids = ids;
            self.built = Some((text, keep));
        }

        /// The window goes away; FoxLayers stays in the menu bar (no Dock icon meanwhile).
        pub fn hide_window(&mut self, ctx: &egui::Context) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            if let Some(a) = app() {
                a.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory);
                a.hide(None);
            }
            self.hidden = true;
        }

        /// Back: the Dock icon, the window, in front.
        pub fn show_window(&mut self, ctx: &egui::Context) {
            if let Some(a) = app() {
                a.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Regular);
                a.unhide(None);
                #[allow(deprecated)]
                a.activateIgnoringOtherApps(true);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.hidden = false;
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    /// Not on this system: closing the window quits.
    #[derive(Default)]
    pub struct MenuBar {
        pub hidden: bool,
    }

    impl MenuBar {
        pub fn available(&self) -> bool {
            false
        }
        pub fn tick(&mut self, _: &egui::Context, _: &[Ws], _: bool, _: f32) -> Vec<Event> {
            Vec::new()
        }
        pub fn activate(&self) {}
        pub fn take_quit(&mut self, _: &egui::Context) -> bool {
            false
        }
        pub fn hide_window(&mut self, _: &egui::Context) {}
        pub fn show_window(&mut self, ctx: &egui::Context) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.hidden = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn ws(id: u64, group: Group, title: &str) -> Ws {
        Ws {
            id,
            repo: PathBuf::from("/w/shop-api"),
            title: title.into(),
            said: String::new(),
            branch: "agent/x".into(),
            base: "main".into(),
            kind: AgentKind::Claude,
            model: String::new(),
            group,
            why: "asks: may it run tests?".into(),
            asks: false,
            secs: Some(75),
            step: None,
            files: 1,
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
    fn the_most_urgent_chat_sets_the_mood() {
        assert_eq!(mood(&[]), Mood::Idle);
        assert_eq!(mood(&[ws(1, Group::Done, "a")]), Mood::Idle);
        assert_eq!(mood(&[ws(1, Group::Ready, "a")]), Mood::Ready);
        assert_eq!(
            mood(&[ws(1, Group::Ready, "a"), ws(2, Group::Working, "b")]),
            Mood::Working
        );
        assert_eq!(
            mood(&[ws(2, Group::Working, "b"), ws(3, Group::NeedsYou, "c")]),
            Mood::NeedsYou
        );
    }

    #[test]
    fn frames_cycle_and_exist() {
        let (a, wait) = frame_at(Mood::Working, 0.0);
        assert_eq!(a, "run1");
        assert!((wait - 0.13).abs() < 1e-9);
        assert_eq!(frame_at(Mood::Working, 0.14).0, "run2");
        assert_eq!(frame_at(Mood::Working, 0.53).0, "run1", "round again");
        assert_eq!(frame_at(Mood::Idle, 2.0).0, "sleep2");
        for m in [Mood::Idle, Mood::Working, Mood::NeedsYou, Mood::Ready] {
            for name in frames(m).0 {
                let path = format!("{}/assets/menubar/{name}.png", env!("CARGO_MANIFEST_DIR"));
                let img = image::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
                assert_eq!((img.width(), img.height()), (36, 36), "{name}");
            }
        }
    }

    #[test]
    fn menu_lines_put_who_needs_you_first() {
        let all = [
            ws(1, Group::Working, "Fix login"),
            ws(2, Group::Done, "Old"),
            ws(3, Group::NeedsYou, "Write tests for the orders API"),
            ws(4, Group::Ready, "Rate limit"),
        ];
        let lines = menu_lines(&all);
        let ids: Vec<u64> = lines.iter().map(|l| l.1).collect();
        assert_eq!(ids, [3, 1, 4], "merged chats aren't listed");
        assert!(lines[0]
            .2
            .starts_with("!  Write tests for the orders API — shop-api · "));
        assert!(lines[1].2.starts_with("●  Fix login"));
        assert_eq!(
            summary(&all),
            "1 working · 1 needs you · 1 ready for review"
        );
        assert_eq!(summary(&[]), "No agent is working");
    }
}
