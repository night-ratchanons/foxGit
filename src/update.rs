//! Updates: the "a new version is available" check against the project's GitHub Releases, and
//! installing it — downloaded and checked in the background, swapped in when FoxLayers quits or
//! restarts.
//!
//! The repository is taken from `FOXGIT_REPO` or, in GitHub Actions release builds, from the
//! automatic `GITHUB_REPOSITORY` variable — so local/dev builds simply don't check.
//! `FOXGIT_UPDATE_URL` (at run time) points at a release JSON on a mirror instead (same shape as
//! GitHub's `releases/latest`, with `browser_download_url`s on the mirror).
//!
//! Trust: every download must match the release's `SHA256SUMS.txt`. A build with an update key
//! (`packaging/update-key.pub`, embedded by build.rs) also needs `SHA256SUMS.txt.minisig`, a
//! minisign signature of that file by the key. On macOS the new app's code signature must be
//! intact, and once FoxLayers is signed with a Developer ID the new app must come from the same
//! team (Apple-anchored), so an ad-hoc or foreign-signed app is never swapped in.

pub mod appcast;
pub mod tool;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `owner/name` of the repository releases are published to.
pub const REPO: Option<&str> = match option_env!("FOXGIT_REPO") {
    Some(r) => Some(r),
    None => option_env!("GITHUB_REPOSITORY"),
};

/// minisign public key (the base64 line) releases are signed with — see build.rs.
const PUBLIC_KEY: Option<&str> = option_env!("FOXGIT_UPDATE_PUBKEY");

/// The website's appcast (Sparkle format, `{platform}` filled in) — see build.rs. When set,
/// updates come from there instead of GitHub Releases.
const APPCAST: Option<&str> = option_env!("FOXLAYERS_APPCAST");
/// The Ed25519 key the appcast and its downloads are signed with (base64).
const ED_KEY: Option<&str> = option_env!("FOXLAYERS_ED_PUBKEY");

/// This copy's platform in the appcast's name: macos-arm64, macos-x64, windows-x64, linux-x64 …
pub fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "x64",
    };
    format!("{os}-{arch}")
}

/// The appcast to read: `FOXLAYERS_APPCAST` at run time (to try a mirror or a staging site),
/// else the one compiled in.
fn appcast_url() -> Option<String> {
    let url = std::env::var("FOXLAYERS_APPCAST")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .or_else(|| APPCAST.map(String::from))?;
    Some(url.trim().replace("{platform}", &platform()))
}

pub fn repo_url() -> Option<String> {
    REPO.map(|r| format!("https://github.com/{r}"))
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Release notes (the appcast's description; GitHub's body).
    #[serde(default, rename = "body")]
    pub notes: String,
    /// From the website's appcast: the signed download for this platform.
    #[serde(skip)]
    pub enclosure: Option<appcast::Enclosure>,
}

impl Release {
    pub fn version(&self) -> &str {
        self.tag_name.trim_start_matches(['v', 'V'])
    }

    /// The release's page (release notes, downloads).
    pub fn page(&self) -> String {
        if !self.html_url.is_empty() {
            return self.html_url.clone();
        }
        repo_url()
            .map(|r| format!("{r}/releases"))
            .unwrap_or_default()
    }

    fn asset_url(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.as_str())
    }
}

/// What a finished update check sends back: (asked from the menu, result).
pub type CheckResult = (bool, Result<Option<Release>, String>);

/// Where to ask for the newest release: a mirror's JSON, or GitHub.
fn feed_url() -> Option<String> {
    if let Some(u) = std::env::var("FOXGIT_UPDATE_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
    {
        return Some(u.trim().to_string());
    }
    REPO.map(|r| format!("https://api.github.com/repos/{r}/releases/latest"))
}

/// Whether this build looks for updates at all.
pub fn enabled() -> bool {
    appcast_url().is_some() || feed_url().is_some()
}

/// The newest release in the website's appcast, if it's newer than this build. The feed must
/// be signed by the compiled-in key.
fn check_appcast(url: &str) -> Result<Option<Release>, String> {
    let Some(key) = ED_KEY else {
        return Err("This build has no update key (packaging/update-ed.pub)".into());
    };
    let mut r = agent(false)
        .get(url)
        .call()
        .map_err(|e| format!("Network error: {e}"))?;
    match r.status().as_u16() {
        200 => {}
        404 => return Ok(None),
        s => return Err(format!("the update feed returned HTTP {s}")),
    }
    let body = r
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    appcast::verify_feed(&body, key)?;
    let items = appcast::parse(&String::from_utf8_lossy(&body))?;
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    Ok(
        appcast::newest(&items, VERSION, os, std::env::consts::ARCH).map(|(it, enc)| Release {
            tag_name: it.shown_version().to_string(),
            html_url: it.notes_link.clone().unwrap_or_default(),
            draft: false,
            prerelease: false,
            assets: Vec::new(),
            notes: it.notes.clone(),
            enclosure: Some(enc),
        }),
    )
}

fn agent(download: bool) -> ureq::Agent {
    let cfg = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(format!("FoxLayers/{VERSION}"))
        .timeout_connect(Some(Duration::from_secs(20)));
    let cfg = if download {
        cfg.timeout_recv_response(Some(Duration::from_secs(60)))
    } else {
        cfg.timeout_global(Some(Duration::from_secs(15)))
    };
    cfg.build().into()
}

/// The newest published release, if it is newer than this build.
pub fn check() -> Result<Option<Release>, String> {
    if let Some(url) = appcast_url() {
        return check_appcast(&url);
    }
    let Some(url) = feed_url() else {
        return Err("This build doesn't know where its releases are published".into());
    };
    let mut r = agent(false)
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Network error: {e}"))?;
    match r.status().as_u16() {
        200 => {}
        404 => return Ok(None), // no release yet
        s => return Err(format!("GitHub returned HTTP {s}")),
    }
    let rel: Release = r.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok((!rel.draft && !rel.prerelease && is_newer(rel.version(), VERSION)).then_some(rel))
}

/// Compare dotted versions numerically ("0.10.0" > "0.9.3"); pre-release suffixes are ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// How FoxLayers was installed
// ---------------------------------------------------------------------------

/// How this copy of FoxLayers was installed, i.e. whether it can replace itself.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // each OS detects only its own kind
pub enum Install {
    /// macOS: the FoxLayers.app we run from.
    MacApp(PathBuf),
    /// Windows: installed by the Setup .exe (`all_users` = under Program Files).
    WinSetup { all_users: bool },
    /// Linux: the binary from the .tar.gz, in a folder we may write to.
    LinuxBin(PathBuf),
    /// No in-place update (the reason); the Update button opens the release page instead.
    Manual(String),
}

impl Install {
    pub fn detect() -> Install {
        let exe = std::env::current_exe();
        #[cfg(unix)]
        let exe = exe.and_then(|p| p.canonicalize());
        match exe {
            Ok(exe) => detect_from(&exe),
            Err(e) => Install::Manual(format!("can't find FoxLayers's own program file ({e})")),
        }
    }

    pub fn automatic(&self) -> bool {
        !matches!(self, Install::Manual(_))
    }

    /// One line for Settings.
    pub fn describe(&self) -> String {
        match self {
            Install::MacApp(p) => format!("Replaces {}", p.display()),
            Install::WinSetup { all_users: true } => "Runs the Setup for all users".into(),
            Install::WinSetup { all_users: false } => "Runs the Setup (no admin needed)".into(),
            Install::LinuxBin(p) => format!("Replaces {}", p.display()),
            Install::Manual(why) => format!("Manual: {why}"),
        }
    }

    /// The release file this kind of install updates from.
    fn asset_name(&self, version: &str) -> Option<String> {
        match self {
            Install::MacApp(_) => Some(format!("FoxLayers-{version}-macos.dmg")),
            Install::WinSetup { .. } => Some(format!("FoxLayers-{version}-windows-x64-setup.exe")),
            Install::LinuxBin(_) => Some(format!("FoxLayers-{version}-linux-x64.tar.gz")),
            Install::Manual(_) => None,
        }
    }
}

fn detect_from(exe: &Path) -> Install {
    #[cfg(target_os = "macos")]
    {
        let bundle = exe
            .parent()
            .filter(|p| p.ends_with("Contents/MacOS"))
            .and_then(|p| p.parent()?.parent())
            .filter(|b| b.extension().is_some_and(|e| e == "app"));
        let Some(bundle) = bundle else {
            return Install::Manual("FoxLayers isn't running from FoxLayers.app".into());
        };
        if bundle.to_string_lossy().contains("/AppTranslocation/") {
            return Install::Manual(
                "macOS runs this FoxLayers from a temporary copy — move FoxLayers.app to the \
                 Applications folder, then update"
                    .into(),
            );
        }
        let dir = bundle.parent().unwrap_or(Path::new("/"));
        if !writable(dir) {
            return Install::Manual(format!(
                "no permission to replace FoxLayers in {}",
                dir.display()
            ));
        }
        Install::MacApp(bundle.to_path_buf())
    }
    #[cfg(windows)]
    {
        let dir = exe.parent().unwrap_or(Path::new("."));
        if !dir.join("unins000.exe").exists() {
            return Install::Manual(
                "this is the portable copy — download the new version from the release page".into(),
            );
        }
        let under = |var: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .is_some_and(|p| !p.as_os_str().is_empty() && exe.starts_with(p))
        };
        Install::WinSetup {
            all_users: under("ProgramFiles") || under("ProgramW6432") || under("ProgramFiles(x86)"),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = exe.parent().unwrap_or(Path::new("/"));
        if exe.starts_with("/usr") || exe.starts_with("/opt") || !writable(dir) {
            return Install::Manual(
                "installed by the package manager — install the new .deb from the release page"
                    .into(),
            );
        }
        Install::LinuxBin(exe.to_path_buf())
    }
}

#[cfg(unix)]
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".foxgit-update-{}", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

// ---------------------------------------------------------------------------
// Download, check, stage
// ---------------------------------------------------------------------------

/// A downloaded, checked update waiting to be installed.
#[derive(Clone, Debug)]
pub struct Staged {
    pub version: String,
    what: StagedFile,
    log: PathBuf,
}

#[derive(Clone, Debug)]
enum StagedFile {
    MacApp { new_app: PathBuf, target: PathBuf },
    WinSetup { exe: PathBuf, all_users: bool },
    LinuxBin { new_bin: PathBuf, target: PathBuf },
}

/// Folder for update downloads: `<app data>/updates`.
pub fn work_dir() -> Option<PathBuf> {
    eframe::storage_dir(crate::DATA_DIR).map(|d| d.join("updates"))
}

/// Download the release's file for `install`, check it and get it ready to install.
/// `progress(done, total)` is called while downloading (`total` is 0 when unknown).
pub fn prepare(
    rel: &Release,
    install: &Install,
    dir: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Staged, String> {
    if let Install::Manual(why) = install {
        return Err(why.clone());
    }
    if let Some(enc) = &rel.enclosure {
        let key = ED_KEY.ok_or("this build has no update key")?;
        return prepare_signed(rel, enc, key, install, dir, progress);
    }
    let version = rel.version().to_string();
    let name = install
        .asset_name(&version)
        .ok_or("no automatic update for this copy")?;
    let file_url = rel
        .asset_url(&name)
        .ok_or_else(|| format!("the release has no {name}"))?;
    let sums_url = rel
        .asset_url("SHA256SUMS.txt")
        .ok_or("the release has no SHA256SUMS.txt")?;

    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let agent = agent(true);
    let sums = get_text(&agent, sums_url)?;
    if let Some(key) = PUBLIC_KEY {
        let sig_url = rel
            .asset_url("SHA256SUMS.txt.minisig")
            .ok_or("the release isn't signed (no SHA256SUMS.txt.minisig) — not installing it")?;
        verify_signature(key, sums.as_bytes(), &get_text(&agent, sig_url)?)?;
    }
    let want = expected_hash(&sums, &name)
        .ok_or_else(|| format!("{name} is not listed in SHA256SUMS.txt"))?;
    let file = dir.join(&name);
    let got = download(&agent, file_url, &file, progress)?;
    if got != want {
        let _ = std::fs::remove_file(&file);
        return Err(format!(
            "{name} doesn't match SHA256SUMS.txt — not installing it"
        ));
    }

    let what = match install {
        Install::MacApp(target) => {
            let new_app = mac_extract(&file, dir)?;
            mac_check_signature(target, &new_app)?;
            StagedFile::MacApp {
                new_app,
                target: target.clone(),
            }
        }
        Install::WinSetup { all_users } => StagedFile::WinSetup {
            exe: file,
            all_users: *all_users,
        },
        Install::LinuxBin(target) => StagedFile::LinuxBin {
            new_bin: linux_extract(&file, dir, &version)?,
            target: target.clone(),
        },
        Install::Manual(why) => return Err(why.clone()),
    };
    Ok(Staged {
        version,
        what,
        log: dir.join("update.log"),
    })
}

/// An appcast download: fetched, its Ed25519 signature (and length) checked, then unpacked like
/// a GitHub release file (.zip / .dmg on macOS, the Setup .exe, the Linux .tar.gz).
fn prepare_signed(
    rel: &Release,
    enc: &appcast::Enclosure,
    key: &str,
    install: &Install,
    dir: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Staged, String> {
    let version = rel.version().to_string();
    let name = enc
        .url
        .split(['?', '#'])
        .next()
        .and_then(|u| u.rsplit('/').next())
        .filter(|n| !n.is_empty() && !n.contains(".."))
        .unwrap_or("update.bin")
        .to_string();
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let file = dir.join(&name);
    download(&agent(true), &enc.url, &file, progress)?;
    let data = std::fs::read(&file).map_err(|e| e.to_string())?;
    if enc.length > 0 && data.len() as u64 != enc.length {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{name} has the wrong size — not installing it"));
    }
    if let Err(e) = appcast::verify_file(&data, &enc.signature, key) {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{name}: {e} — not installing it"));
    }
    drop(data);
    let lower = name.to_lowercase();
    let what = match install {
        Install::MacApp(target) => {
            let new_app = if lower.ends_with(".zip") {
                mac_unzip(&file, dir)?
            } else {
                mac_extract(&file, dir)?
            };
            mac_check_signature(target, &new_app)?;
            StagedFile::MacApp {
                new_app,
                target: target.clone(),
            }
        }
        Install::WinSetup { all_users } => StagedFile::WinSetup {
            exe: file,
            all_users: *all_users,
        },
        Install::LinuxBin(target) => StagedFile::LinuxBin {
            new_bin: linux_extract(&file, dir, &version)?,
            target: target.clone(),
        },
        Install::Manual(why) => return Err(why.clone()),
    };
    Ok(Staged {
        version,
        what,
        log: dir.join("update.log"),
    })
}

/// Unpack a zipped .app (how Sparkle ships macOS apps) with `ditto`.
fn mac_unzip(zip: &Path, dir: &Path) -> Result<PathBuf, String> {
    let out = dir.join("unzipped");
    let _ = std::fs::remove_dir_all(&out);
    run(Command::new("ditto").arg("-x").arg("-k").arg(zip).arg(&out))?;
    std::fs::read_dir(&out)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension() == Some(OsStr::new("app")))
        .ok_or_else(|| "the .zip has no app in it".to_string())
}

fn get_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let mut r = agent
        .get(url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    if r.status() != 200 {
        return Err(format!(
            "download failed: HTTP {} ({url})",
            r.status().as_u16()
        ));
    }
    r.body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("download failed: {e}"))
}

/// Stream `url` into `to` (via a `.part` file); returns the SHA-256 (lowercase hex).
fn download(
    agent: &ureq::Agent,
    url: &str,
    to: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<String, String> {
    let mut r = agent
        .get(url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    if r.status() != 200 {
        return Err(format!(
            "download failed: HTTP {} ({url})",
            r.status().as_u16()
        ));
    }
    let total = r.body().content_length().unwrap_or(0);
    let mut reader = r.body_mut().with_config().limit(2 << 30).reader();
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let part = to.with_file_name(format!("{name}.part"));
    let mut out =
        std::fs::File::create(&part).map_err(|e| format!("can't write {}: {e}", part.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let (mut done, mut shown) = (0u64, 0u64);
    progress(0, total);
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("can't write {}: {e}", part.display()))?;
        hash.update(&buf[..n]);
        done += n as u64;
        if done - shown >= 256 * 1024 {
            shown = done;
            progress(done, total);
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if total > 0 && done != total {
        return Err("download was cut off".into());
    }
    progress(done, total);
    std::fs::rename(&part, to).map_err(|e| e.to_string())?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The hash `SHA256SUMS.txt` lists for `name` (`sha256sum` format, optional `*` binary marker).
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then(|| hash.to_ascii_lowercase())
    })
}

/// minisign signature (`.minisig` text) of `data` by `key` (base64 public key line).
/// Legacy (non-prehashed) signatures are accepted: they only matter for huge files.
fn verify_signature(key: &str, data: &[u8], sig: &str) -> Result<(), String> {
    let key = minisign_verify::PublicKey::from_base64(key.trim())
        .map_err(|e| format!("this build's update key is invalid ({e})"))?;
    let sig = minisign_verify::Signature::decode(sig)
        .map_err(|e| format!("the release's signature is unreadable ({e})"))?;
    key.verify(data, &sig, true).map_err(|_| {
        "the release's signature doesn't match this build's key — not installing it".into()
    })
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let name = cmd.get_program().to_string_lossy().to_string();
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Copy FoxLayers.app out of the .dmg into `dir`.
fn mac_extract(dmg: &Path, dir: &Path) -> Result<PathBuf, String> {
    let mnt = dir.join("mnt");
    std::fs::create_dir_all(&mnt).map_err(|e| e.to_string())?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mnt)
        .arg(dmg))?;
    let app = dir.join("FoxLayers.app");
    let copied = run(Command::new("ditto")
        .arg(mnt.join("FoxLayers.app"))
        .arg(&app));
    if run(Command::new("hdiutil").arg("detach").arg(&mnt)).is_err() {
        let _ = run(Command::new("hdiutil").args(["detach", "-force"]).arg(&mnt));
    }
    copied?;
    let _ = std::fs::remove_dir(&mnt);
    let _ = std::fs::remove_file(dmg);
    Ok(app)
}

/// The new app must have an intact signature and the same bundle id; when the running app is
/// signed with a Developer ID, the new one must be signed by the same team (Apple-anchored).
fn mac_check_signature(current: &Path, new: &Path) -> Result<(), String> {
    run(Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(new))
    .map_err(|e| {
        format!("the new FoxLayers.app's signature is broken — not installing it ({e})")
    })?;
    let bundle_id = |app: &Path| {
        run(Command::new("plutil")
            .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
            .arg(app.join("Contents/Info.plist")))
        .map(|s| s.trim().to_string())
    };
    if bundle_id(new)? != bundle_id(current)? {
        return Err(
            "the download isn't FoxLayers (different bundle id) — not installing it".into(),
        );
    }
    if let Some(team) = mac_team(current) {
        run(Command::new("codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(team_requirement(&team))
            .arg(new))
        .map_err(|_| {
            format!("the new FoxLayers.app isn't signed by the same developer ({team}) — not installing it")
        })?;
    }
    Ok(())
}

/// Team id of a Developer ID-signed app (None for ad-hoc / unsigned).
fn mac_team(app: &Path) -> Option<String> {
    let out = Command::new("codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    team_from_codesign(&String::from_utf8_lossy(&out.stderr))
}

fn team_from_codesign(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(String::from)
}

/// `codesign -R` requirement: signed through Apple's CA by this team.
fn team_requirement(team: &str) -> String {
    format!("-R=anchor apple generic and certificate leaf[subject.OU] = \"{team}\"")
}

/// Unpack the .tar.gz and return the new `foxlayers` binary.
fn linux_extract(tar: &Path, dir: &Path, version: &str) -> Result<PathBuf, String> {
    run(Command::new("tar").arg("-xzf").arg(tar).arg("-C").arg(dir))?;
    let _ = std::fs::remove_file(tar);
    let bin = dir
        .join(format!("FoxLayers-{version}-linux-x64"))
        .join("foxlayers");
    if bin.is_file() {
        Ok(bin)
    } else {
        Err("foxlayers is missing from the download".into())
    }
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

/// `sh -c` script, args: pid new target relaunch. Waits for FoxLayers to quit, swaps the app in
/// (the old one stays if any step fails), then optionally starts the new version with
/// `FOXGIT_UPDATED=1` (it comes to the front and says it was updated). Started directly, not
/// with `open`, so it keeps FoxLayers's environment.
const MAC_SWAP: &str = r#"
pid=$1 new=$2 target=$3 relaunch=$4
n=0
while kill -0 "$pid" 2>/dev/null; do
  sleep 0.2; n=$((n + 1)); [ $n -lt 1500 ] || exit 1
done
dir=$(dirname "$target")
tmp="$dir/.FoxLayers-update.app" old="$dir/.FoxLayers-old.app"
rm -rf "$tmp" "$old"
ok=0
if ditto "$new" "$tmp" && mv "$target" "$old"; then
  if mv "$tmp" "$target"; then ok=1; else mv "$old" "$target"; fi
fi
rm -rf "$tmp" "$old" "$new"
[ $ok = 1 ] && echo "updated $target" || echo "update failed, kept the old FoxLayers"
xattr -dr com.apple.quarantine "$target" 2>/dev/null
[ "$relaunch" = 1 ] && FOXGIT_UPDATED=1 exec "$target/Contents/MacOS/foxlayers" >/dev/null 2>&1
exit 0
"#;

/// Same for the Linux binary.
const LINUX_SWAP: &str = r#"
pid=$1 new=$2 target=$3 relaunch=$4
n=0
while kill -0 "$pid" 2>/dev/null; do
  sleep 0.2; n=$((n + 1)); [ $n -lt 1500 ] || exit 1
done
if cp "$new" "$target.new" && chmod 755 "$target.new" && mv -f "$target.new" "$target"; then
  echo "updated $target"
else
  rm -f "$target.new"; echo "update failed, kept the old FoxLayers"
fi
rm -f "$new"
[ "$relaunch" = 1 ] && FOXGIT_UPDATED=1 exec "$target" >/dev/null 2>&1
exit 0
"#;

impl Staged {
    /// Start installing; it finishes after this process has quit (the caller quits next).
    /// `relaunch` opens the new version afterwards.
    pub fn install(&self, relaunch: bool) -> Result<(), String> {
        let pid = std::process::id().to_string();
        let flag = if relaunch { "1" } else { "0" };
        match &self.what {
            StagedFile::MacApp { new_app, target } => helper(
                MAC_SWAP,
                &[
                    pid.as_ref(),
                    new_app.as_os_str(),
                    target.as_os_str(),
                    flag.as_ref(),
                ],
                &self.log,
            ),
            StagedFile::LinuxBin { new_bin, target } => helper(
                LINUX_SWAP,
                &[
                    pid.as_ref(),
                    new_bin.as_os_str(),
                    target.as_os_str(),
                    flag.as_ref(),
                ],
                &self.log,
            ),
            StagedFile::WinSetup { exe, all_users } => {
                // Inno Setup closes FoxLayers if it is still running, installs over it, and
                // starts it again with /RELAUNCH=1 (see packaging/windows/foxlayers.iss).
                let mut c = Command::new(exe);
                c.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
                    .arg(if *all_users {
                        "/ALLUSERS"
                    } else {
                        "/CURRENTUSER"
                    })
                    .arg(format!("/LOG={}", self.log.display()));
                if relaunch {
                    c.arg("/RELAUNCH=1");
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const DETACHED_PROCESS: u32 = 0x0000_0008;
                    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                    c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                }
                c.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map(drop)
                    .map_err(|e| format!("can't start the Setup: {e}"))
            }
        }
    }
}

/// Run an install script detached from FoxLayers (own process group, output to the log).
fn helper(script: &str, args: &[&OsStr], log: &Path) -> Result<(), String> {
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("can't write {}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = Command::new("/bin/sh");
    c.arg("-c")
        .arg(script)
        .arg("foxgit-update")
        .args(args)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn()
        .map(drop)
        .map_err(|e| format!("can't start the installer: {e}"))
}

// ---------------------------------------------------------------------------
// Background flow for the app
// ---------------------------------------------------------------------------

pub enum Stage {
    Idle,
    Downloading {
        done: u64,
        total: u64,
    },
    Ready(Staged),
    Failed(String),
    /// Install started (FoxLayers is quitting).
    Installing,
}

enum Msg {
    Progress(u64, u64),
    Done(Result<Staged, String>),
}

/// Download state of the update the check found.
pub struct Updater {
    install: Option<Install>,
    pub stage: Stage,
    rx: Option<Receiver<Msg>>,
}

impl Default for Updater {
    fn default() -> Self {
        Updater {
            install: None,
            stage: Stage::Idle,
            rx: None,
        }
    }
}

impl Updater {
    /// How this copy is installed (detected once).
    pub fn install(&mut self) -> &Install {
        self.install.get_or_insert_with(Install::detect)
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Download and check `rel` on a thread.
    pub fn start(&mut self, rel: &Release, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let install = self.install().clone();
        let Some(dir) = work_dir() else {
            self.stage = Stage::Failed("no folder for app data".into());
            return;
        };
        let (tx, rx) = channel();
        let (rel, ctx) = (rel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let p = tx.clone();
            let c = ctx.clone();
            let res = prepare(&rel, &install, &dir, &move |done, total| {
                let _ = p.send(Msg::Progress(done, total));
                c.request_repaint();
            });
            let _ = tx.send(Msg::Done(res));
            ctx.request_repaint();
        });
        self.stage = Stage::Downloading { done: 0, total: 0 };
        self.rx = Some(rx);
    }

    /// Apply finished work; returns the result once the download is done.
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let rx = self.rx.as_ref()?;
        let mut finished = None;
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Progress(done, total) => self.stage = Stage::Downloading { done, total },
                Msg::Done(res) => finished = Some(res),
            }
        }
        let res = finished?;
        self.rx = None;
        Some(match res {
            Ok(st) => {
                let v = st.version.clone();
                self.stage = Stage::Ready(st);
                Ok(v)
            }
            Err(e) => {
                self.stage = Stage::Failed(e.clone());
                Err(e)
            }
        })
    }

    /// Start installing the downloaded update (FoxLayers must quit right after).
    pub fn install_now(&mut self, relaunch: bool) -> Result<(), String> {
        let Stage::Ready(st) = &self.stage else {
            return Err("no update is ready".into());
        };
        st.install(relaunch)?;
        self.stage = Stage::Installing;
        Ok(())
    }

    /// Dev only: show a state without a real release.
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, state: &str) {
        self.stage = match state {
            "downloading" => Stage::Downloading {
                done: 5_400_000,
                total: 8_000_000,
            },
            "failed" => Stage::Failed("the release has no FoxLayers-9.9.9-macos.dmg".into()),
            "ready" => Stage::Ready(Staged {
                version: "9.9.9".into(),
                what: StagedFile::LinuxBin {
                    new_bin: PathBuf::from("/nonexistent"),
                    target: PathBuf::from("/nonexistent"),
                },
                log: std::env::temp_dir().join("foxgit-demo-update.log"),
            }),
            _ => Stage::Idle,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to GitHub: `FOXGIT_REPO=BurntSushi/ripgrep cargo test live_check -- --ignored`
    #[test]
    #[ignore]
    fn live_check() {
        let rel = super::check()
            .expect("check failed")
            .expect("expected a newer release");
        assert!(rel.html_url.starts_with("https://github.com/"), "{rel:?}");
        assert!(!rel.assets.is_empty());
    }

    #[test]
    fn version_order() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
    }

    #[test]
    fn reads_checksums() {
        let sums =
            "ab12  FoxLayers-1.0.0-macos.dmg\nCD34 *foxlayers_1.0.0_amd64.deb\n\nee  install.sh\n";
        assert_eq!(
            expected_hash(sums, "FoxLayers-1.0.0-macos.dmg").as_deref(),
            Some("ab12")
        );
        assert_eq!(
            expected_hash(sums, "foxlayers_1.0.0_amd64.deb").as_deref(),
            Some("cd34")
        );
        assert_eq!(expected_hash(sums, "FoxLayers-1.0.0"), None);
        assert_eq!(expected_hash(sums, "missing"), None);
    }

    #[test]
    fn reads_team_id() {
        let signed = "Executable=/Applications/FoxLayers.app/Contents/MacOS/foxlayers\n\
                      Authority=Developer ID Application: Fox (AB12CD34EF)\n\
                      TeamIdentifier=AB12CD34EF\n";
        assert_eq!(team_from_codesign(signed).as_deref(), Some("AB12CD34EF"));
        assert_eq!(
            team_from_codesign("Signature=adhoc\nTeamIdentifier=not set\n"),
            None
        );
        assert_eq!(team_from_codesign("TeamIdentifier=X\" or true\n"), None);
        assert_eq!(
            team_requirement("AB12CD34EF"),
            "-R=anchor apple generic and certificate leaf[subject.OU] = \"AB12CD34EF\""
        );
    }

    #[test]
    fn release_json_with_assets() {
        let rel: Release = serde_json::from_str(
            r#"{"tag_name":"v1.2.3","assets":[{"name":"SHA256SUMS.txt","browser_download_url":"http://m/S","size":9}]}"#,
        )
        .unwrap();
        assert_eq!(rel.version(), "1.2.3");
        assert_eq!(rel.asset_url("SHA256SUMS.txt"), Some("http://m/S"));
        assert_eq!(
            Install::LinuxBin("/x".into())
                .asset_name("1.2.3")
                .as_deref(),
            Some("FoxLayers-1.2.3-linux-x64.tar.gz")
        );
        assert_eq!(Install::Manual("no".into()).asset_name("1"), None);
    }

    // --- minisign signatures, made with ring the way `minisign -S -l` does ---

    fn b64(data: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    /// (public key line, .minisig text) for `data`.
    fn sign(seed: u8, key_id: [u8; 8], data: &[u8]) -> (String, String) {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let kp = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let mut pk = b"Ed".to_vec();
        pk.extend_from_slice(&key_id);
        pk.extend_from_slice(kp.public_key().as_ref());
        let sig = kp.sign(data);
        let mut bin = b"Ed".to_vec();
        bin.extend_from_slice(&key_id);
        bin.extend_from_slice(sig.as_ref());
        let trusted = "timestamp:1764200000\tfile:SHA256SUMS.txt";
        let mut global = sig.as_ref().to_vec();
        global.extend_from_slice(trusted.as_bytes());
        let text = format!(
            "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {trusted}\n{}\n",
            b64(&bin),
            b64(kp.sign(&global).as_ref())
        );
        (b64(&pk), text)
    }

    #[test]
    fn checks_minisign_signatures() {
        let sums = b"ab12  FoxLayers-1.0.0-macos.dmg\n";
        let (key, sig) = sign(7, [1; 8], sums);
        verify_signature(&key, sums, &sig).unwrap();
        // tampered file
        assert!(verify_signature(&key, b"ff00  FoxLayers-1.0.0-macos.dmg\n", &sig).is_err());
        // someone else's key (also a different key id)
        let (other, _) = sign(8, [2; 8], sums);
        assert!(verify_signature(&other, sums, &sig).is_err());
        // same key id, different key
        let (same_id, _) = sign(9, [1; 8], sums);
        assert!(verify_signature(&same_id, sums, &sig).is_err());
        // tampered trusted comment
        let bad = sig.replace("timestamp:1764200000", "timestamp:1764200001");
        assert!(verify_signature(&key, sums, &bad).is_err());
        assert!(verify_signature(&key, sums, "garbage").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn detects_mac_bundle() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("FoxLayers.app/Contents/MacOS/foxlayers");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert_eq!(
            detect_from(&exe),
            Install::MacApp(t.path().join("FoxLayers.app"))
        );
        assert!(!detect_from(&t.path().join("target/release/foxlayers")).automatic());
        let moved = Path::new(
            "/private/var/folders/x/AppTranslocation/1/d/FoxLayers.app/Contents/MacOS/foxlayers",
        );
        assert!(matches!(detect_from(moved), Install::Manual(m) if m.contains("Applications")));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn detects_linux_install() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("foxlayers");
        assert_eq!(detect_from(&exe), Install::LinuxBin(exe.clone()));
        assert!(!detect_from(Path::new("/usr/bin/foxgit")).automatic());
    }

    #[cfg(unix)]
    #[test]
    fn a_signed_appcast_download_is_checked_and_swapped_in() {
        use base64::Engine;
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src/FoxLayers-9.9.9-linux-x64");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("foxlayers"), "#!/bin/sh\necho new\n").unwrap();
        let tgz = t.path().join("rel.tar.gz");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(t.path().join("src"))
            .arg("FoxLayers-9.9.9-linux-x64")
            .status()
            .unwrap()
            .success());
        let bytes = std::fs::read(&tgz).unwrap();
        let name = "FoxLayers-9.9.9-linux-x64.tar.gz";
        let base = serve(vec![(name.into(), bytes.clone())]);
        let kp = appcast::key_pair(&base64::engine::general_purpose::STANDARD.encode([3u8; 32]))
            .unwrap();
        let key = appcast::public_of(&kp);
        let enc = appcast::Enclosure {
            url: format!("{base}/{name}"),
            length: bytes.len() as u64,
            os: None,
            signature: appcast::sign_file(&bytes, &kp),
        };
        let rel = |enc: &appcast::Enclosure| Release {
            tag_name: "9.9.9".into(),
            html_url: String::new(),
            draft: false,
            prerelease: false,
            assets: Vec::new(),
            notes: String::new(),
            enclosure: Some(enc.clone()),
        };
        let target = t.path().join("bin/foxlayers");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "old").unwrap();
        let install = Install::LinuxBin(target.clone());
        let dir = t.path().join("updates");
        // signed by another key: refused
        let mut forged = enc.clone();
        forged.signature = appcast::sign_file(
            &bytes,
            &appcast::key_pair(&base64::engine::general_purpose::STANDARD.encode([4u8; 32]))
                .unwrap(),
        );
        let err =
            prepare_signed(&rel(&forged), &forged, &key, &install, &dir, &|_, _| {}).unwrap_err();
        assert!(err.contains("signature"), "{err}");
        // the wrong size: refused
        let mut short = enc.clone();
        short.length += 1;
        let err =
            prepare_signed(&rel(&short), &short, &key, &install, &dir, &|_, _| {}).unwrap_err();
        assert!(err.contains("size"), "{err}");
        // good: staged and swapped in
        let st = prepare_signed(&rel(&enc), &enc, &key, &install, &dir, &|_, _| {}).unwrap();
        assert_eq!(st.version, "9.9.9");
        // the swap waits for "FoxLayers" (here: a short sleep) to quit
        let mut fake = Command::new("sleep").arg("0.3").spawn().unwrap();
        let StagedFile::LinuxBin {
            new_bin,
            target: tgt,
        } = &st.what
        else {
            panic!("a Linux binary is staged")
        };
        helper(
            LINUX_SWAP,
            &[
                fake.id().to_string().as_ref(),
                new_bin.as_os_str(),
                tgt.as_os_str(),
                "0".as_ref(),
            ],
            &st.log,
        )
        .unwrap();
        fake.wait().unwrap();
        for _ in 0..100 {
            if std::fs::read_to_string(&target)
                .unwrap_or_default()
                .contains("echo new")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(std::fs::read_to_string(&target)
            .unwrap()
            .contains("echo new"));
    }

    /// A local HTTP server for a few files (one request per connection).
    #[cfg(unix)]
    fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        use std::io::BufRead;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                }
                let mut s = s;
                match files.iter().find(|(n, _)| path == format!("/{n}")) {
                    Some((_, body)) => {
                        let _ = write!(
                            s,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = s.write_all(body);
                    }
                    None => {
                        let _ = s.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
            }
        });
        format!("http://{addr}")
    }

    #[cfg(unix)]
    fn sha_hex(data: &[u8]) -> String {
        Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[cfg(unix)]
    fn release(base: &str, names: &[&str]) -> Release {
        Release {
            tag_name: "v9.9.9".into(),
            html_url: String::new(),
            draft: false,
            prerelease: false,
            assets: names
                .iter()
                .map(|n| Asset {
                    name: n.to_string(),
                    browser_download_url: format!("{base}/{n}"),
                })
                .collect(),
            notes: String::new(),
            enclosure: None,
        }
    }

    /// Linux flow end to end with a fake release: download, checksum, unpack, swap after "quit".
    #[cfg(unix)]
    #[test]
    fn downloads_checks_and_swaps_a_binary() {
        let t = tempfile::tempdir().unwrap();
        // the "release": a .tar.gz with FoxLayers-9.9.9-linux-x64/foxgit
        let src = t.path().join("src/FoxLayers-9.9.9-linux-x64");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("foxlayers"), "#!/bin/sh\necho new\n").unwrap();
        let tgz = t.path().join("rel.tar.gz");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(t.path().join("src"))
            .arg("FoxLayers-9.9.9-linux-x64")
            .status()
            .unwrap()
            .success());
        let tar_bytes = std::fs::read(&tgz).unwrap();
        let name = "FoxLayers-9.9.9-linux-x64.tar.gz";
        let sums = format!("{}  {name}\n", sha_hex(&tar_bytes));
        let base = serve(vec![
            (name.into(), tar_bytes.clone()),
            ("SHA256SUMS.txt".into(), sums.into_bytes()),
            (
                "bad/SHA256SUMS.txt".into(),
                format!("{}  {name}\n", "0".repeat(64)).into_bytes(),
            ),
        ]);

        let target = t.path().join("bin/foxgit");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "old").unwrap();
        let install = Install::LinuxBin(target.clone());
        let dir = t.path().join("updates");

        // wrong checksum: refused, nothing staged
        let mut bad = release(&base, &[name, "SHA256SUMS.txt"]);
        bad.assets[1].browser_download_url = format!("{base}/bad/SHA256SUMS.txt");
        let err = prepare(&bad, &install, &dir, &|_, _| {}).unwrap_err();
        assert!(err.contains("doesn't match"), "{err}");
        // missing file in the release
        let err = prepare(
            &release(&base, &["SHA256SUMS.txt"]),
            &install,
            &dir,
            &|_, _| {},
        )
        .unwrap_err();
        assert!(err.contains("has no"), "{err}");

        let seen = std::sync::Mutex::new(Vec::new());
        let st = prepare(
            &release(&base, &[name, "SHA256SUMS.txt"]),
            &install,
            &dir,
            &|d, n| seen.lock().unwrap().push((d, n)),
        )
        .unwrap();
        assert_eq!(st.version, "9.9.9");
        let seen = seen.into_inner().unwrap();
        assert_eq!(
            seen.last(),
            Some(&(tar_bytes.len() as u64, tar_bytes.len() as u64))
        );

        // the swap waits for "FoxLayers" (here: a short sleep) to quit
        let mut fake = Command::new("sleep").arg("0.5").spawn().unwrap();
        let StagedFile::LinuxBin {
            new_bin,
            target: tgt,
        } = &st.what
        else {
            panic!()
        };
        helper(
            LINUX_SWAP,
            &[
                fake.id().to_string().as_ref(),
                new_bin.as_os_str(),
                tgt.as_os_str(),
                "0".as_ref(),
            ],
            &st.log,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        fake.wait().unwrap();
        for _ in 0..100 {
            if std::fs::read_to_string(&target).unwrap() != "old" {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "#!/bin/sh\necho new\n"
        );
        let log = std::fs::read_to_string(&st.log).unwrap();
        assert!(log.contains("updated"), "{log}");
    }

    /// macOS flow end to end: a real .dmg with an ad-hoc signed FoxLayers.app.
    #[cfg(target_os = "macos")]
    #[test]
    fn stages_and_swaps_a_mac_app() {
        let t = tempfile::tempdir().unwrap();
        let make_app = |dir: &Path, version: &str| {
            let app = dir.join("FoxLayers.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>dev.foxgit.FoxLayers</string>\
                     <key>CFBundleExecutable</key><string>foxgit</string>\
                     <key>CFBundleShortVersionString</key><string>{version}</string>\
                     </dict></plist>\n"
                ),
            )
            .unwrap();
            let bin = app.join("Contents/MacOS/foxgit");
            std::fs::write(&bin, "#!/bin/sh\n").unwrap();
            assert!(Command::new("chmod")
                .arg("755")
                .arg(&bin)
                .status()
                .unwrap()
                .success());
            run(Command::new("codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app))
            .unwrap();
            app
        };
        let installed = make_app(&t.path().join("Applications"), "1.0.0");
        let stage = t.path().join("stage");
        make_app(&stage, "9.9.9");
        let dmg = t.path().join("FoxLayers-9.9.9-macos.dmg");
        run(Command::new("hdiutil")
            .args([
                "create",
                "-quiet",
                "-volname",
                "FoxLayers test",
                "-format",
                "UDZO",
                "-srcfolder",
            ])
            .arg(&stage)
            .arg(&dmg))
        .unwrap();
        let bytes = std::fs::read(&dmg).unwrap();
        let name = "FoxLayers-9.9.9-macos.dmg";
        let base = serve(vec![
            (name.into(), bytes.clone()),
            (
                "SHA256SUMS.txt".into(),
                format!("{}  {name}\n", sha_hex(&bytes)).into_bytes(),
            ),
        ]);

        let install = Install::MacApp(installed.clone());
        let dir = t.path().join("updates");
        let st = prepare(
            &release(&base, &[name, "SHA256SUMS.txt"]),
            &install,
            &dir,
            &|_, _| {},
        )
        .unwrap();
        let StagedFile::MacApp { new_app, target } = &st.what else {
            panic!("{st:?}")
        };
        assert!(new_app.join("Contents/MacOS/foxgit").exists());
        assert!(!dir.join("mnt").exists(), "the .dmg is detached");

        // an app with another bundle id is refused
        let other = t.path().join("other");
        let o = make_app(&other, "9.9.9");
        let plist = o.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist).unwrap();
        std::fs::write(&plist, text.replace("dev.foxgit.FoxLayers", "com.evil.App")).unwrap();
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&o))
        .unwrap();
        assert!(mac_check_signature(&installed, &o)
            .unwrap_err()
            .contains("bundle id"));
        // a modified (broken signature) app is refused
        std::fs::write(o.join("Contents/MacOS/foxgit"), "#!/bin/sh\necho evil\n").unwrap();
        assert!(mac_check_signature(&installed, &o)
            .unwrap_err()
            .contains("signature"));

        let mut fake = Command::new("sleep").arg("0.5").spawn().unwrap();
        helper(
            MAC_SWAP,
            &[
                fake.id().to_string().as_ref(),
                new_app.as_os_str(),
                target.as_os_str(),
                "0".as_ref(),
            ],
            &st.log,
        )
        .unwrap();
        fake.wait().unwrap();
        let version = || {
            run(Command::new("plutil")
                .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
                .arg(installed.join("Contents/Info.plist")))
            .unwrap_or_default()
        };
        for _ in 0..100 {
            if version().trim() == "9.9.9" {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(version().trim(), "9.9.9");
        let left: Vec<_> = std::fs::read_dir(installed.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(left, ["FoxLayers.app"]);
        run(Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(&installed))
        .unwrap();
    }
}
