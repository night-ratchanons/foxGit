#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window on Windows release builds

mod absorb;
mod account;
mod agent_review;
mod agents;
mod aicommit;
mod app;
mod askpass;
mod bisect;
mod branchdnd;
mod branchops;
mod branchtree;
mod branchui;
mod browse;
mod browser;
mod cleanup;
mod cli;
mod clickup;
mod codeline;
mod compare;
mod conflict;
mod desktop;
mod diffopts;
mod diffview;
mod editor;
mod filehist;
mod filetree;
mod floating;
mod git;
mod gitflow;
mod github;
mod graph;
mod guard;
mod highlight;
mod histfilter;
mod home;
mod hub;
mod icons;
mod imagediff;
mod inbox;
mod instance;
mod lfs;
mod linear;
mod liveserve;
mod look;
mod markdown;
mod menubar;
mod mergecheck;
mod mermaid;
mod mission;
mod nav;
mod notifications;
mod palette;
mod partial;
mod preview;
mod prform;
mod prompts;
mod quicklook;
mod radar;
mod rebase;
mod repotools;
mod restore;
mod rewrite;
mod runner;
mod search;
mod shell;
mod shellenv;
mod signing;
mod sound;
mod sparse;
mod splitdiff;
mod submodule;
mod tabs;
mod teamcfg;
mod terminal;
mod theme;
mod undo;
mod update;
mod usage;
mod views;
mod watch;
mod wc;
mod wordiff;
mod worktree;

use eframe::egui;

/// The product's name (window title, menus, messages).
pub const APP_NAME: &str = "FoxLayers";
/// The folder FoxLayers keeps its data in (saved state, agent worktrees, usage, hooks): still
/// "FoxGit", the app's name before the rename, so chats, worktrees and settings carry on.
pub const DATA_DIR: &str = "FoxGit";

fn main() -> eframe::Result {
    // Started by an agent's hook (`foxlayers --agent-hook`)? Tell the running app and exit.
    if let Some(code) = agents::hooks::client_main() {
        std::process::exit(code);
    }
    // Started by git/ssh to ask for a password? Answer it and exit (no window).
    if let Some(code) = askpass::client_main() {
        std::process::exit(code);
    }
    // `foxlayers status`, `foxlayers agent new …` … (cli.rs); otherwise the folders to open
    let initial_repos = match cli::main() {
        cli::Outcome::Exit(code) => std::process::exit(code),
        cli::Outcome::Gui(paths) => paths,
    };
    migrate_storage();
    // Already running? Hand the folders to that window instead of opening a second one.
    let lock = instance::lock_path();
    if std::env::var_os("FOXGIT_NEW_INSTANCE").is_none() {
        if let Some(l) = &lock {
            if instance::forward(l, &initial_repos) {
                return Ok(());
            }
        }
    }
    let incoming = lock.as_deref().and_then(instance::listen);
    install_crash_log();
    shellenv::init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(APP_NAME)
        .with_inner_size([1320.0, 820.0])
        .with_min_inner_size([800.0, 500.0]);
    // macOS: the GL surfaces can be transparent (the floating wolf's round window,
    // `app/floating.rs`); the main window itself is covered by its panels
    if cfg!(target_os = "macos") {
        viewport = viewport.with_transparent(true);
    }
    // Window / Dock / taskbar icon (eframe also sets the Dock icon on macOS).
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/foxlayers-512.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    // Dev only: `FOXGIT_SHOT` runs (scripted screenshots) keep the window hidden and never take
    // focus — it's painted anyway (see `FoxGitApp::shot_logic`), so nothing pops up on screen.
    // `FOXGIT_SHOT_VISIBLE=1` shows it.
    // `FOXGIT_START_HIDDEN=1` (dev): start in the menu bar only, the window hidden
    #[cfg(debug_assertions)]
    if app::shot_hidden() || std::env::var_os("FOXGIT_START_HIDDEN").is_some() {
        viewport = viewport.with_visible(false).with_active(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        // Thai / CJK / other scripts in commit messages and file names are rendered with
        // system fonts loaded on demand (eframe `system_fonts` feature).
        system_font_fallback: true,
        ..Default::default()
    };

    eframe::run_native(
        // eframe keeps the saved state under this name: the data folder, not the display name
        DATA_DIR,
        options,
        Box::new(move |cc| {
            let _ = instance::CTX.set(cc.egui_ctx.clone());
            Ok(Box::new(app::FoxGitApp::new(cc, initial_repos, incoming)))
        }),
    )
}

/// Where a panic report is written (shown to the user on the next start).
pub fn crash_log_path() -> Option<std::path::PathBuf> {
    eframe::storage_dir(DATA_DIR).map(|d| d.join("crash.log"))
}

fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(path) = crash_log_path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let report = format!(
                "FoxLayers {} ({} {}) — {}\n{info}\n\n{}\n",
                update::VERSION,
                std::env::consts::OS,
                std::env::consts::ARCH,
                chrono::Local::now().to_rfc3339(),
                std::backtrace::Backtrace::force_capture(),
            );
            let _ = std::fs::write(&path, report);
        }
        default(info);
    }));
}

/// The app used to be called RustTree: carry its saved state (open tabs, projects, settings)
/// over to the new storage folder once.
fn migrate_storage() {
    let (Some(old), Some(new)) = (
        eframe::storage_dir("RustTree"),
        eframe::storage_dir(DATA_DIR),
    ) else {
        return;
    };
    let (from, to) = (old.join("app.ron"), new.join("app.ron"));
    if from.exists() && !to.exists() && std::fs::create_dir_all(&new).is_ok() {
        let _ = std::fs::copy(&from, &to);
    }
}
