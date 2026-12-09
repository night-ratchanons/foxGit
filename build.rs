//! - Windows: embed the FoxLayers icon and version info into foxlayers.exe (Explorer, taskbar, Alt+Tab).
//! - Update key: when `packaging/update-key.pub` (a minisign public key, made by
//!   `scripts/update-key.sh`) exists, its key is compiled in as `FOXGIT_UPDATE_PUBKEY` and
//!   automatic updates then require releases signed by it.
//! - Website updates (the FOXTRACE way, `update/appcast.rs`): `packaging/update-feed.txt` (the
//!   appcast URL, `{platform}` = macos-arm64 / windows-x64 / …) → `FOXLAYERS_APPCAST`, and
//!   `packaging/update-ed.pub` (the Ed25519 public key, base64 — `foxlayers-appcast keygen`
//!   or Sparkle's `generate_keys`) → `FOXLAYERS_ED_PUBKEY`.

fn first_line(path: &str) -> Option<String> {
    println!("cargo:rerun-if-changed={path}");
    std::fs::read_to_string(path).ok().and_then(|t| {
        t.lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .map(String::from)
    })
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon/foxlayers.ico");
    if let Some(url) = first_line("packaging/update-feed.txt") {
        println!("cargo:rustc-env=FOXLAYERS_APPCAST={url}");
    }
    if let Some(key) = first_line("packaging/update-ed.pub") {
        println!("cargo:rustc-env=FOXLAYERS_ED_PUBKEY={key}");
    }
    println!("cargo:rerun-if-changed=packaging/update-key.pub");
    if let Ok(text) = std::fs::read_to_string("packaging/update-key.pub") {
        // minisign .pub: "untrusted comment: …" then the base64 key
        let key = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"));
        match key {
            Some(k) => println!("cargo:rustc-env=FOXGIT_UPDATE_PUBKEY={k}"),
            None => println!("cargo:warning=packaging/update-key.pub has no key line"),
        }
    }
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/foxlayers.ico")
            .set("ProductName", "FoxLayers")
            .set("FileDescription", "FoxLayers — AI agents and Git")
            .set(
                "LegalCopyright",
                "© 2026 FoxLayers contributors (MIT License)",
            );
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
