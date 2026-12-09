//! `foxlayers appcast …` — making the website's update feeds when releasing (see
//! docs/RELEASING.md). Not for everyday use; it's in the app's own binary so no extra tool is
//! needed:
//!
//! ```text
//! foxlayers appcast keygen [key-file]       a new Ed25519 key (keep the file secret; the
//!                                           public key it prints goes in packaging/update-ed.pub)
//! foxlayers appcast pubkey <key-file>       the public key of a key file
//! foxlayers appcast build --key <file> --version <v> --url <download-url-prefix>
//!                         [--notes <file>] [--out <dir>] <release files…>
//! ```
//!
//! `build` writes `<out>/<platform>.xml` (signed Sparkle appcasts: macos-arm64, macos-x64,
//! windows-x64, linux-x64 … from the files' names) and `<out>/latest.json` (version, notes and
//! the downloads per platform — for the website's download page). Keys are Sparkle-compatible:
//! a key exported with Sparkle's `generate_keys -x` works too.

use super::appcast::{self, Enclosure, Item};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage:
  foxlayers appcast keygen [key-file]
  foxlayers appcast pubkey <key-file>
  foxlayers appcast build --key <file> --version <v> --url <download-url-prefix> [--notes <file>] [--out <dir>] <files…>";

/// Run `foxlayers appcast <args>`; the process exit code.
pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("foxlayers appcast: {e}");
            1
        }
    }
}

fn default_key_file() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".foxlayers-release/update-ed.key")
}

fn run_inner(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("keygen") => {
            let file = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(default_key_file);
            if file.exists() {
                return Err(format!(
                    "{} exists — a new key would lock out every installed copy",
                    file.display()
                ));
            }
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let seed = appcast::new_seed()?;
            std::fs::write(&file, format!("{seed}\n")).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
            }
            let public = appcast::public_of(&appcast::key_pair(&seed)?);
            println!(
                "Secret key: {} (back it up; never commit it)",
                file.display()
            );
            println!("Public key: {public}");
            println!("Put the public key in packaging/update-ed.pub and commit that.");
            Ok(())
        }
        Some("pubkey") => {
            let file = args.get(1).ok_or(USAGE)?;
            println!("{}", appcast::public_of(&load_key(Path::new(file))?));
            Ok(())
        }
        Some("build") => build(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

fn load_key(file: &Path) -> Result<ring::signature::Ed25519KeyPair, String> {
    let text =
        std::fs::read_to_string(file).map_err(|e| format!("can't read {}: {e}", file.display()))?;
    appcast::key_pair(&text)
}

/// The appcast platforms a release file serves, from its name (FoxLayers-0.3.0-macos.dmg …).
pub fn platforms_of(name: &str) -> Vec<&'static str> {
    let n = name.to_lowercase();
    let mac = n.ends_with(".dmg") || n.ends_with(".zip") && n.contains("macos");
    if mac && n.contains("macos") {
        if n.contains("arm64") || n.contains("aarch64") {
            vec!["macos-arm64"]
        } else if n.contains("x64") || n.contains("x86_64") || n.contains("intel") {
            vec!["macos-x64"]
        } else {
            // a universal build serves both
            vec!["macos-arm64", "macos-x64"]
        }
    } else if n.contains("windows") && n.ends_with("setup.exe") {
        vec![if n.contains("arm64") {
            "windows-arm64"
        } else {
            "windows-x64"
        }]
    } else if n.contains("linux") && n.ends_with(".tar.gz") {
        vec![if n.contains("arm64") || n.contains("aarch64") {
            "linux-arm64"
        } else {
            "linux-x64"
        }]
    } else {
        Vec::new()
    }
}

fn build(args: &[String]) -> Result<(), String> {
    let (mut key, mut version, mut url, mut notes, mut out) = (None, None, None, None, None);
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--key" => key = Some(val()?),
            "--version" => version = Some(val()?),
            "--url" => url = Some(val()?),
            "--notes" => notes = Some(val()?),
            "--out" => out = Some(val()?),
            f if !f.starts_with("--") => files.push(PathBuf::from(f)),
            other => return Err(format!("unknown option {other}\n{USAGE}")),
        }
    }
    let kp = load_key(Path::new(&key.ok_or(USAGE)?))?;
    let version = version.ok_or(USAGE)?.trim_start_matches('v').to_string();
    let prefix = url.ok_or(USAGE)?;
    let prefix = if prefix.ends_with('/') {
        prefix
    } else {
        format!("{prefix}/")
    };
    let notes = match notes {
        Some(f) => std::fs::read_to_string(&f).map_err(|e| format!("can't read {f}: {e}"))?,
        None => String::new(),
    };
    let out = PathBuf::from(out.unwrap_or_else(|| "dist/updates".into()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let date = chrono::Utc::now().to_rfc2822();
    let mut downloads = Vec::new();
    let mut written = 0;
    for f in &files {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| format!("{} isn't a file", f.display()))?;
        let platforms = platforms_of(&name);
        if platforms.is_empty() {
            println!(
                "skipped {name} (not a macOS .dmg / .zip, Windows Setup .exe or Linux .tar.gz)"
            );
            continue;
        }
        let data = std::fs::read(f).map_err(|e| format!("can't read {}: {e}", f.display()))?;
        let enclosure = Enclosure {
            url: format!("{prefix}{name}"),
            length: data.len() as u64,
            os: None,
            signature: appcast::sign_file(&data, &kp),
        };
        for platform in platforms {
            let item = Item {
                title: format!("FoxLayers {version}"),
                version: version.clone(),
                short_version: version.clone(),
                notes: notes.clone(),
                date: date.clone(),
                minimum_system: platform.starts_with("macos").then(|| "11.0".to_string()),
                enclosures: vec![enclosure.clone()],
                ..Default::default()
            };
            let feed = appcast::sign_feed(&appcast::render("FoxLayers", &[item]), &kp);
            let path = out.join(format!("{platform}.xml"));
            std::fs::write(&path, feed).map_err(|e| e.to_string())?;
            println!("wrote {} ← {name}", path.display());
            written += 1;
            downloads.push(serde_json::json!({
                "platform": platform,
                "file": name,
                "url": enclosure.url,
                "size": enclosure.length,
            }));
        }
    }
    if written == 0 {
        return Err("no release files given".into());
    }
    let latest = serde_json::json!({
        "name": "FoxLayers",
        "version": version,
        "date": date,
        "notes": notes,
        "downloads": downloads,
    });
    let path = out.join("latest.json");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&latest).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    println!("wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_files_map_to_platforms() {
        assert_eq!(
            platforms_of("FoxLayers-0.3.0-macos.dmg"),
            ["macos-arm64", "macos-x64"]
        );
        assert_eq!(
            platforms_of("FoxLayers-0.3.0-macOS-arm64.zip"),
            ["macos-arm64"]
        );
        assert_eq!(
            platforms_of("FoxLayers-0.3.0-windows-x64-setup.exe"),
            ["windows-x64"]
        );
        assert_eq!(
            platforms_of("FoxLayers-0.3.0-linux-x64.tar.gz"),
            ["linux-x64"]
        );
        assert!(platforms_of("SHA256SUMS.txt").is_empty());
        assert!(
            platforms_of("FoxLayers-0.3.0-windows-x64.zip").is_empty(),
            "portable zip"
        );
    }

    #[test]
    fn build_writes_signed_feeds_the_app_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("k");
        std::fs::write(&key, appcast::new_seed().unwrap()).unwrap();
        let public = appcast::public_of(&load_key(&key).unwrap());
        let dmg = dir.path().join("FoxLayers-0.3.0-macos.dmg");
        std::fs::write(&dmg, b"dmg bytes").unwrap();
        let exe = dir.path().join("FoxLayers-0.3.0-windows-x64-setup.exe");
        std::fs::write(&exe, b"exe bytes").unwrap();
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, "- Watch ClickUp Lists").unwrap();
        let out = dir.path().join("updates");
        let s = |p: &Path| p.display().to_string();
        run_inner(&[
            "build".into(),
            "--key".into(),
            s(&key),
            "--version".into(),
            "v0.3.0".into(),
            "--url".into(),
            "https://example.com/download".into(),
            "--notes".into(),
            s(&notes),
            "--out".into(),
            s(&out),
            s(&dmg),
            s(&exe),
        ])
        .unwrap();
        for platform in ["macos-arm64", "macos-x64", "windows-x64"] {
            let feed = std::fs::read(out.join(format!("{platform}.xml"))).unwrap();
            appcast::verify_feed(&feed, &public).unwrap();
            let items = appcast::parse(&String::from_utf8_lossy(&feed)).unwrap();
            let e = &items[0].enclosures[0];
            assert_eq!(items[0].notes, "- Watch ClickUp Lists");
            let file = if platform.starts_with("macos") {
                b"dmg bytes".as_slice()
            } else {
                b"exe bytes".as_slice()
            };
            appcast::verify_file(file, &e.signature, &public).unwrap();
            assert!(e
                .url
                .starts_with("https://example.com/download/FoxLayers-0.3.0-"));
        }
        let latest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("latest.json")).unwrap())
                .unwrap();
        assert_eq!(latest["version"], "0.3.0");
        assert_eq!(latest["downloads"].as_array().unwrap().len(), 3);
        // a key file that exists is never overwritten
        assert!(run_inner(&["keygen".into(), s(&key)]).is_err());
    }
}
