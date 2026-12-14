//! System notifications ("Agent finished", "needs you", CI, review requests …).
//!
//! On macOS, run from FoxLayers.app: the system's own notification centre
//! (`UNUserNotificationCenter`) — in FoxLayers' name and icon, permission asked once (the first
//! notification, or Settings → Notifications), shown while FoxLayers is in front too when that's
//! on, and a click opens the chat it's about (`take_clicks`). Everywhere else — and from
//! `cargo run`, which has no app bundle (the notification centre refuses such a process) —
//! `desktop::notify` as before (`osascript` on macOS, shown as Script Editor's).

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// Settings → Notifications (`Saved::notifications`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// System notifications at all.
    pub on: bool,
    /// Also while FoxLayers is the window in front (off = only while you're in another app or
    /// it's closed into the menu bar).
    pub in_front: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            on: true,
            in_front: false,
        }
    }
}

/// Whether FoxLayers may show notifications (macOS, from the app).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Not read yet.
    Unknown,
    /// Never asked: the first notification (or Send a test) asks.
    NotAsked,
    Allowed,
    /// Turned off — only System Settings can turn it back on.
    Denied,
    /// Not the system's notification centre (another OS, or not run from FoxLayers.app).
    Fallback,
}

impl Permission {
    fn from_u8(v: u8) -> Permission {
        match v {
            1 => Permission::NotAsked,
            2 => Permission::Allowed,
            3 => Permission::Denied,
            4 => Permission::Fallback,
            _ => Permission::Unknown,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            Permission::Unknown => 0,
            Permission::NotAsked => 1,
            Permission::Allowed => 2,
            Permission::Denied => 3,
            Permission::Fallback => 4,
        }
    }
}

/// A notification clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// About this chat (of this run of FoxLayers).
    Chat(u64),
    /// Anything else — or a chat of an earlier run (chat ids are used again after a restart).
    App,
}

static PERMISSION: AtomicU8 = AtomicU8::new(0);
static SEQ: AtomicU64 = AtomicU64::new(0);
static CLICKS: Mutex<Vec<Click>> = Mutex::new(Vec::new());
/// Sent before permission was decided: shown once it's granted.
static PENDING: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// This run of FoxLayers (in each notification's identifier).
fn session() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        t ^ (u64::from(std::process::id()) << 40)
    })
}

/// A notification's identifier: `foxlayers.<session>.<n>[.chat-<id>]`.
fn identifier(session: u64, n: u64, chat: Option<u64>) -> String {
    match chat {
        Some(id) => format!("foxlayers.{session}.{n}.chat-{id}"),
        None => format!("foxlayers.{session}.{n}"),
    }
}

/// What a click on the notification `id` opens (`session` = this run's).
fn click_of(id: &str, session: u64) -> Click {
    let mut parts = id.split('.');
    if parts.next() != Some("foxlayers") {
        return Click::App;
    }
    if parts.next().and_then(|s| s.parse::<u64>().ok()) != Some(session) {
        return Click::App;
    }
    let _n = parts.next();
    parts
        .next()
        .and_then(|c| c.strip_prefix("chat-"))
        .and_then(|c| c.parse().ok())
        .map(Click::Chat)
        .unwrap_or(Click::App)
}

fn wake() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

fn set_permission(p: Permission) {
    PERMISSION.store(p.to_u8(), Ordering::Relaxed);
    // dev: `FOXGIT_NOTIFY_PROBE=1` prints what the notification centre says (a wrapped debug
    // build, to see the native path work without a release bundle)
    #[cfg(debug_assertions)]
    if std::env::var_os("FOXGIT_NOTIFY_PROBE").is_some() {
        eprintln!("notifications: {p:?} (native: {})", native());
    }
    wake();
}

/// The system's notification centre is used (macOS, run from FoxLayers.app).
pub fn native() -> bool {
    // never from tests or scripted screenshots
    if cfg!(test) || std::env::var_os("FOXGIT_SHOT").is_some() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        mac::bundled()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// At start: clicks reach this context; the permission is read.
pub fn install(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    if !native() {
        set_permission(Permission::Fallback);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        mac::install();
        mac::refresh();
    }
}

/// Whether notifications may show (read again with `refresh`).
pub fn permission() -> Permission {
    Permission::from_u8(PERMISSION.load(Ordering::Relaxed))
}

/// Read the permission again (Settings → Notifications opening: it may have changed in System
/// Settings meanwhile).
pub fn refresh() {
    #[cfg(target_os = "macos")]
    if native() {
        mac::refresh();
    }
}

/// Ask for permission (the system's dialog, once; after that it answers at once).
pub fn ask() {
    #[cfg(target_os = "macos")]
    if native() {
        mac::ask();
    }
}

/// Show a notification (`chat` = what a click opens). Callers decide when (`Prefs`, focus).
pub fn send(title: &str, body: &str, chat: Option<u64>) {
    if cfg!(test) {
        return;
    }
    if !native() {
        crate::desktop::notify(title, body);
        return;
    }
    let id = identifier(session(), SEQ.fetch_add(1, Ordering::Relaxed), chat);
    match permission() {
        Permission::Allowed => {
            #[cfg(target_os = "macos")]
            mac::send(&id, title, body);
        }
        Permission::Denied => {}
        _ => {
            // not decided (or not read yet): keep it, ask — it shows once allowed
            if let Ok(mut p) = PENDING.lock() {
                p.push((id, title.to_string(), body.to_string()));
                let excess = p.len().saturating_sub(5);
                p.drain(..excess);
            }
            ask();
        }
    }
}

/// Notifications clicked since last asked.
pub fn take_clicks() -> Vec<Click> {
    CLICKS
        .lock()
        .map(|mut c| std::mem::take(&mut *c))
        .unwrap_or_default()
}

/// System Settings → Notifications → FoxLayers.
pub fn open_system_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=dev.foxgit.FoxGit")
            .status();
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{click_of, session, set_permission, wake, Permission, CLICKS, PENDING};
    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AnyThread};
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
        UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
        UNNotificationResponse, UNNotificationSettings, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use std::ptr::NonNull;
    use std::sync::OnceLock;

    /// Run from an app bundle with an identifier — the notification centre raises an exception
    /// for any other process.
    pub fn bundled() -> bool {
        static B: OnceLock<bool> = OnceLock::new();
        *B.get_or_init(|| {
            let b = NSBundle::mainBundle();
            b.bundleIdentifier().is_some() && b.bundlePath().to_string().ends_with(".app")
        })
    }

    fn center() -> Retained<UNUserNotificationCenter> {
        UNUserNotificationCenter::currentNotificationCenter()
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements; `Delegate` has no Drop.
        #[unsafe(super(NSObject))]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// FoxLayers in front: show it anyway (it's only sent when wanted — `Prefs`).
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _n: &UNNotification,
                done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                done.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
            }

            /// A click: the chat it's about.
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                r: &UNNotificationResponse,
                done: &DynBlock<dyn Fn()>,
            ) {
                let id = r.notification().request().identifier().to_string();
                if let Ok(mut c) = CLICKS.lock() {
                    c.push(click_of(&id, session()));
                }
                wake();
                done.call(());
            }
        }
    );

    /// The delegate (kept for the whole run — the centre only holds it weakly).
    pub fn install() {
        let this = Delegate::alloc().set_ivars(());
        // SAFETY: NSObject's designated initializer on a freshly allocated object
        let d: Retained<Delegate> = unsafe { msg_send![super(this), init] };
        center().setDelegate(Some(ProtocolObject::from_ref(&*d)));
        std::mem::forget(d);
    }

    fn status(s: UNAuthorizationStatus) -> Permission {
        match s {
            UNAuthorizationStatus::NotDetermined => Permission::NotAsked,
            UNAuthorizationStatus::Denied => Permission::Denied,
            _ => Permission::Allowed,
        }
    }

    pub fn refresh() {
        let block = RcBlock::new(|s: NonNull<UNNotificationSettings>| {
            // SAFETY: the centre hands over a valid settings object for the call
            let s = unsafe { s.as_ref() };
            set_permission(status(s.authorizationStatus()));
        });
        center().getNotificationSettingsWithCompletionHandler(&block);
    }

    pub fn ask() {
        let block = RcBlock::new(|granted: Bool, _e: *mut NSError| {
            set_permission(if granted.as_bool() {
                Permission::Allowed
            } else {
                Permission::Denied
            });
            let waiting = PENDING
                .lock()
                .map(|mut p| std::mem::take(&mut *p))
                .unwrap_or_default();
            if granted.as_bool() {
                for (id, title, body) in waiting {
                    send(&id, &title, &body);
                }
            }
        });
        center().requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &block,
        );
    }

    /// No sound of its own: FoxLayers plays its (`sound.rs`, Settings → Notifications).
    pub fn send(id: &str, title: &str, body: &str) {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        let req = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(id),
            &content,
            None,
        );
        center().addNotificationRequest_withCompletionHandler(&req, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_opens_the_chat_of_this_run_only() {
        let s = 77;
        let id = identifier(s, 3, Some(12));
        assert_eq!(id, "foxlayers.77.3.chat-12");
        assert_eq!(click_of(&id, s), Click::Chat(12));
        // an earlier run's chat 12 may be another chat now
        assert_eq!(click_of(&id, 78), Click::App);
        assert_eq!(click_of(&identifier(s, 4, None), s), Click::App);
        assert_eq!(click_of("something.else", s), Click::App);
        assert_eq!(click_of("foxlayers.77.5.chat-x", s), Click::App);
    }

    #[test]
    fn permission_round_trips_and_prefs_load_from_nothing() {
        for p in [
            Permission::Unknown,
            Permission::NotAsked,
            Permission::Allowed,
            Permission::Denied,
            Permission::Fallback,
        ] {
            assert_eq!(Permission::from_u8(p.to_u8()), p);
        }
        let p: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p, Prefs::default());
        assert!(p.on && !p.in_front);
    }
}
