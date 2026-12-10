//! Updates from the website, the way FOXTRACE does it: a [Sparkle](https://sparkle-project.org)
//! appcast per platform (`https://<site>/updates/macos-arm64.xml` …), the feed signed and every
//! download signed with Ed25519 — the same formats Sparkle's `generate_appcast` / `sign_update`
//! write, so one set of tools (and the website) serves both apps.
//!
//! Pure and unit-tested: [`parse`] (the feed → items), [`verify_feed`] (the
//! `<!-- sparkle-signatures: … -->` block at its end), [`verify_file`] (an enclosure's
//! `sparkle:edSignature`), [`newest`] (the item for this platform), and for the release tool
//! ([`render`], [`sign_feed`], [`sign_file`]).

use base64::Engine;
use ring::signature::{self, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const SPARKLE_NS: &str = "http://www.andymatuschak.org/xml-namespaces/sparkle";

/// One release in the feed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub title: String,
    /// `sparkle:version` (what's compared).
    pub version: String,
    /// `sparkle:shortVersionString` (what's shown), else `version`.
    pub short_version: String,
    /// `<description>`: the release notes (HTML or Markdown).
    pub notes: String,
    /// `sparkle:releaseNotesLink`.
    pub notes_link: Option<String>,
    pub date: String,
    pub minimum_system: Option<String>,
    /// `sparkle:hardwareRequirements` (e.g. "arm64").
    pub hardware: Option<String>,
    pub enclosures: Vec<Enclosure>,
}

/// A download of a release.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Enclosure {
    pub url: String,
    pub length: u64,
    /// `sparkle:os` ("macos" / "windows" / "linux"; none = the feed's own platform).
    pub os: Option<String>,
    /// `sparkle:edSignature` (base64 Ed25519 signature of the file).
    pub signature: String,
}

impl Item {
    pub fn shown_version(&self) -> &str {
        if self.short_version.is_empty() {
            &self.version
        } else {
            &self.short_version
        }
    }
}

/// The feed's items, newest first as written.
pub fn parse(xml: &str) -> Result<Vec<Item>, String> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| format!("the update feed isn't valid XML: {e}"))?;
    let sp = |n: &roxmltree::Node, name: &str| -> Option<String> {
        n.children()
            .find(|c| c.tag_name().name() == name && c.tag_name().namespace() == Some(SPARKLE_NS))
            .and_then(|c| c.text())
            .map(|t| t.trim().to_string())
    };
    let plain = |n: &roxmltree::Node, name: &str| -> Option<String> {
        n.children()
            .find(|c| c.tag_name().name() == name && c.tag_name().namespace().is_none())
            .map(|c| c.text().unwrap_or_default().trim().to_string())
    };
    let mut out = Vec::new();
    for item in doc.descendants().filter(|n| n.has_tag_name("item")) {
        let mut it = Item {
            title: plain(&item, "title").unwrap_or_default(),
            version: sp(&item, "version").unwrap_or_default(),
            short_version: sp(&item, "shortVersionString").unwrap_or_default(),
            notes: plain(&item, "description").unwrap_or_default(),
            notes_link: sp(&item, "releaseNotesLink"),
            date: plain(&item, "pubDate").unwrap_or_default(),
            minimum_system: sp(&item, "minimumSystemVersion"),
            hardware: sp(&item, "hardwareRequirements"),
            enclosures: Vec::new(),
        };
        for e in item.children().filter(|c| c.has_tag_name("enclosure")) {
            let attr = |name: &str| e.attribute((SPARKLE_NS, name)).map(String::from);
            // older feeds put the version on the enclosure
            if it.version.is_empty() {
                it.version = attr("version").unwrap_or_default();
            }
            if it.short_version.is_empty() {
                it.short_version = attr("shortVersionString").unwrap_or_default();
            }
            it.enclosures.push(Enclosure {
                url: e.attribute("url").unwrap_or_default().to_string(),
                length: e
                    .attribute("length")
                    .and_then(|l| l.parse().ok())
                    .unwrap_or(0),
                os: attr("os"),
                signature: attr("edSignature").unwrap_or_default(),
            });
        }
        if !it.version.is_empty() {
            out.push(it);
        }
    }
    Ok(out)
}

/// The item and download for this platform (`os` = "macos" / "windows" / "linux", `arch` =
/// "arm64" / "x86_64"), when it is newer than `current`.
pub fn newest(items: &[Item], current: &str, os: &str, arch: &str) -> Option<(Item, Enclosure)> {
    let mut best: Option<(Item, Enclosure)> = None;
    for it in items {
        if it
            .hardware
            .as_deref()
            .is_some_and(|h| !h.split(',').any(|x| arch_matches(x.trim(), arch)))
        {
            continue;
        }
        let Some(enc) = it.enclosures.iter().find(|e| {
            e.os.as_deref()
                .is_none_or(|o| o == os || (o == "macos" && os == "macos"))
        }) else {
            continue;
        };
        if !super::is_newer(it.shown_version(), current) {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(b, _)| super::is_newer(it.shown_version(), b.shown_version()))
        {
            best = Some((it.clone(), enc.clone()));
        }
    }
    best
}

fn arch_matches(want: &str, arch: &str) -> bool {
    match want {
        "arm64" | "aarch64" => arch == "aarch64" || arch == "arm64",
        "x86_64" | "x64" | "amd64" => arch == "x86_64",
        _ => true,
    }
}

fn public_key(b64: &str) -> Result<Vec<u8>, String> {
    let key = B64
        .decode(b64.trim())
        .map_err(|_| "the update key isn't base64".to_string())?;
    if key.len() != 32 {
        return Err("the update key isn't an Ed25519 public key".into());
    }
    Ok(key)
}

fn verify(data: &[u8], sig_b64: &str, key_b64: &str) -> Result<(), String> {
    let key = public_key(key_b64)?;
    let sig = B64
        .decode(sig_b64.trim())
        .map_err(|_| "the signature isn't base64".to_string())?;
    UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(data, &sig)
        .map_err(|_| "the signature doesn't match".to_string())
}

/// Check a feed signed the Sparkle way: `<!-- sparkle-signatures:\nedSignature: …\nlength: n\n-->`
/// at its end signs its first `n` bytes.
pub fn verify_feed(xml: &[u8], key_b64: &str) -> Result<(), String> {
    let text = String::from_utf8_lossy(xml);
    let at = text
        .rfind("<!-- sparkle-signatures:")
        .ok_or("the update feed isn't signed")?;
    let block = &text[at..];
    let field = |name: &str| {
        block
            .lines()
            .find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string()))
    };
    let sig = field("edSignature:").ok_or("the update feed's signature is missing")?;
    let len: usize = field("length:")
        .and_then(|l| l.parse().ok())
        .ok_or("the update feed's signed length is missing")?;
    if len > xml.len() {
        return Err("the update feed is shorter than what was signed".into());
    }
    verify(&xml[..len], &sig, key_b64).map_err(|e| format!("update feed: {e}"))
}

/// Check a download against its `sparkle:edSignature`.
pub fn verify_file(data: &[u8], sig_b64: &str, key_b64: &str) -> Result<(), String> {
    if sig_b64.trim().is_empty() {
        return Err("the download isn't signed (no sparkle:edSignature)".into());
    }
    verify(data, sig_b64, key_b64)
}

// ---------------------------------------------------------------------------
// Writing feeds (the release tool, `src/bin/foxlayers-appcast.rs`)
// ---------------------------------------------------------------------------

/// A private key from its file: the base64 32-byte seed (what `foxlayers-appcast keygen` and
/// Sparkle's `generate_keys -x` write; a 64-byte seed + public key works too).
pub fn key_pair(b64: &str) -> Result<Ed25519KeyPair, String> {
    let raw = B64
        .decode(b64.trim())
        .map_err(|_| "the private key file isn't base64".to_string())?;
    let seed = match raw.len() {
        32 | 64 => &raw[..32],
        _ => return Err("the private key isn't a 32-byte Ed25519 seed".into()),
    };
    Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| "not an Ed25519 seed".to_string())
}

/// The public key (base64 — what goes in `packaging/update-ed.pub`).
pub fn public_of(kp: &Ed25519KeyPair) -> String {
    B64.encode(kp.public_key().as_ref())
}

/// A new private key (base64 seed).
pub fn new_seed() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut seed = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut seed)
        .map_err(|_| "no random numbers".to_string())?;
    Ok(B64.encode(seed))
}

/// `sparkle:edSignature` of a file.
pub fn sign_file(data: &[u8], kp: &Ed25519KeyPair) -> String {
    B64.encode(kp.sign(data).as_ref())
}

/// Append the Sparkle signature block to a feed.
pub fn sign_feed(xml: &str, kp: &Ed25519KeyPair) -> String {
    let sig = B64.encode(kp.sign(xml.as_bytes()).as_ref());
    format!(
        "{xml}<!-- sparkle-signatures:\nedSignature: {sig}\nlength: {}\n-->\n",
        xml.len()
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A feed with these items (not signed yet).
pub fn render(title: &str, items: &[Item]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<rss xmlns:sparkle=\"http://www.andymatuschak.org/xml-namespaces/sparkle\" version=\"2.0\">\n  <channel><title>",
    );
    x.push_str(&esc(title));
    x.push_str("</title>");
    for it in items {
        x.push_str("<item>\n");
        x.push_str(&format!("    <title>{}</title>\n", esc(&it.title)));
        if !it.date.is_empty() {
            x.push_str(&format!("    <pubDate>{}</pubDate>\n", esc(&it.date)));
        }
        x.push_str(&format!(
            "    <sparkle:version>{}</sparkle:version>\n    <sparkle:shortVersionString>{}</sparkle:shortVersionString>\n",
            esc(&it.version),
            esc(it.shown_version())
        ));
        if let Some(m) = &it.minimum_system {
            x.push_str(&format!(
                "    <sparkle:minimumSystemVersion>{}</sparkle:minimumSystemVersion>\n",
                esc(m)
            ));
        }
        if let Some(h) = &it.hardware {
            x.push_str(&format!(
                "    <sparkle:hardwareRequirements>{}</sparkle:hardwareRequirements>\n",
                esc(h)
            ));
        }
        if let Some(l) = &it.notes_link {
            x.push_str(&format!(
                "    <sparkle:releaseNotesLink>{}</sparkle:releaseNotesLink>\n",
                esc(l)
            ));
        }
        if !it.notes.is_empty() {
            x.push_str(&format!(
                "    <description><![CDATA[{}]]></description>\n",
                it.notes.replace("]]>", "]]]]><![CDATA[>")
            ));
        }
        for e in &it.enclosures {
            let os =
                e.os.as_deref()
                    .map(|o| format!(" sparkle:os=\"{}\"", esc(o)))
                    .unwrap_or_default();
            x.push_str(&format!(
                "    <enclosure url=\"{}\" length=\"{}\" type=\"application/octet-stream\"{os} sparkle:edSignature=\"{}\"></enclosure>\n",
                esc(&e.url),
                e.length,
                esc(&e.signature)
            ));
        }
        x.push_str("  </item>");
    }
    x.push_str("</channel>\n</rss>");
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kp() -> Ed25519KeyPair {
        key_pair(&B64.encode([7u8; 32])).unwrap()
    }

    fn release(version: &str, hardware: Option<&str>) -> Item {
        Item {
            title: format!("FoxLayers {version}"),
            version: version.into(),
            short_version: version.into(),
            notes: "<ul><li>Faster history</li></ul>".into(),
            hardware: hardware.map(String::from),
            enclosures: vec![Enclosure {
                url: format!("https://example.com/FoxLayers-{version}-macos.zip"),
                length: 3,
                os: None,
                signature: sign_file(b"abc", &kp()),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_feed_round_trips_and_its_signatures_check() {
        let k = kp();
        let key = public_of(&k);
        let feed = sign_feed(&render("FoxLayers", &[release("0.3.0", Some("arm64"))]), &k);
        verify_feed(feed.as_bytes(), &key).unwrap();
        let items = parse(&feed).unwrap();
        assert_eq!(items.len(), 1);
        let it = &items[0];
        assert_eq!(
            (it.version.as_str(), it.hardware.as_deref()),
            ("0.3.0", Some("arm64"))
        );
        assert_eq!(it.notes, "<ul><li>Faster history</li></ul>");
        verify_file(b"abc", &it.enclosures[0].signature, &key).unwrap();
        assert!(verify_file(b"abd", &it.enclosures[0].signature, &key).is_err());
        // a changed feed or another key fails
        let tampered = feed.replace("0.3.0", "9.3.0");
        assert!(verify_feed(tampered.as_bytes(), &key).is_err());
        let other = public_of(&key_pair(&B64.encode([9u8; 32])).unwrap());
        assert!(verify_feed(feed.as_bytes(), &other).is_err());
        assert!(
            verify_feed(render("x", &[]).as_bytes(), &key).is_err(),
            "unsigned"
        );
        assert!(verify_file(b"abc", "", &key).is_err(), "no signature");
    }

    #[test]
    fn the_newest_item_for_this_platform_wins() {
        let mut win = release("0.4.0", None);
        win.enclosures[0].os = Some("windows".into());
        let items = vec![
            release("0.2.9", None),
            release("0.3.1", Some("arm64")),
            release("0.3.0", Some("x86_64")),
            win,
        ];
        let pick = |os, arch| newest(&items, "0.2.0", os, arch).map(|(i, _)| i.version);
        assert_eq!(pick("macos", "aarch64").as_deref(), Some("0.3.1"));
        assert_eq!(pick("macos", "x86_64").as_deref(), Some("0.3.0"));
        assert_eq!(pick("windows", "x86_64").as_deref(), Some("0.4.0"));
        assert_eq!(
            newest(&items, "0.5.0", "macos", "aarch64"),
            None,
            "nothing newer"
        );
    }

    #[test]
    fn sparkle_feeds_from_other_tools_parse() {
        // the shape generate_appcast writes (versions on the item), and older ones (on the enclosure)
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0">
  <channel><title>App</title><item>
    <title>App 1.2</title>
    <sparkle:version>120</sparkle:version>
    <sparkle:shortVersionString>1.2</sparkle:shortVersionString>
    <sparkle:minimumSystemVersion>13.0</sparkle:minimumSystemVersion>
    <enclosure url="https://example.com/App-1.2.zip" length="42" type="application/octet-stream" sparkle:edSignature="c2ln"></enclosure>
  </item><item><title>App 1.1</title>
    <enclosure url="https://example.com/App-1.1.zip" sparkle:version="110" sparkle:shortVersionString="1.1" length="7" sparkle:edSignature="eA=="/>
  </item></channel></rss>"#;
        let items = parse(xml).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].shown_version(), "1.2");
        assert_eq!(items[0].minimum_system.as_deref(), Some("13.0"));
        assert_eq!(items[0].enclosures[0].length, 42);
        assert_eq!(items[1].shown_version(), "1.1");
        assert_eq!(items[1].version, "110");
        assert!(parse("<rss><channel>").is_err());
    }

    #[test]
    fn keys_from_files() {
        let seed = new_seed().unwrap();
        let k = key_pair(&seed).unwrap();
        assert_eq!(public_of(&key_pair(&seed).unwrap()), public_of(&k));
        assert!(key_pair("bm9wZQ==").is_err());
        assert!(public_key("bm9wZQ==").is_err());
    }

    /// Checks a real Sparkle feed (e.g. one written by `generate_appcast`) with its app's public
    /// key: `SPARKLE_FEED=https://… SPARKLE_KEY=<SUPublicEDKey> cargo test sparkle_live -- --ignored`.
    /// Before a release goes on the website: every feed in `FEEDS` (the workflow's
    /// `website-updates` artifact) is signed with the key compiled into the app, and every file
    /// it offers is in `FILES` with the right size and signature — checked by the same code the
    /// app runs. `FEEDS=dist/updates FILES=dist/release cargo test release_feeds_check -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn release_feeds_check() {
        let Some(key) = option_env!("FOXLAYERS_ED_PUBKEY") else {
            panic!("no packaging/update-ed.pub compiled in");
        };
        let feeds = std::path::PathBuf::from(std::env::var("FEEDS").expect("FEEDS"));
        let files = std::path::PathBuf::from(std::env::var("FILES").expect("FILES"));
        let mut checked = 0;
        for e in std::fs::read_dir(&feeds).expect("FEEDS") {
            let path = e.unwrap().path();
            if path.extension().and_then(|x| x.to_str()) != Some("xml") {
                continue;
            }
            let body = std::fs::read(&path).unwrap();
            verify_feed(&body, key).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let items = parse(&String::from_utf8_lossy(&body)).expect("parse");
            for it in &items {
                for enc in &it.enclosures {
                    let name = enc.url.rsplit('/').next().unwrap();
                    let data =
                        std::fs::read(files.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert_eq!(data.len() as u64, enc.length, "{name}: size");
                    verify_file(&data, &enc.signature, key)
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                    println!(
                        "ok  {} → {} {} ({} bytes)",
                        path.file_name().unwrap().to_string_lossy(),
                        it.shown_version(),
                        name,
                        data.len()
                    );
                    checked += 1;
                }
            }
        }
        assert!(
            checked > 0,
            "no feed with a download in {}",
            feeds.display()
        );
    }

    #[test]
    #[ignore]
    fn sparkle_live() {
        let url = std::env::var("SPARKLE_FEED").expect("SPARKLE_FEED");
        let key = std::env::var("SPARKLE_KEY").expect("SPARKLE_KEY");
        let mut r = ureq::get(&url).call().expect("download");
        let body = r.body_mut().read_to_vec().expect("body");
        verify_feed(&body, &key).expect("the feed's signature");
        let items = parse(&String::from_utf8_lossy(&body)).expect("parse");
        assert!(!items.is_empty());
        println!(
            "{} item(s), newest {}",
            items.len(),
            items[0].shown_version()
        );
    }
}
