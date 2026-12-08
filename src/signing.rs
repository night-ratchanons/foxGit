//! Commit signatures: a seal in the commit list and a badge in the commit details for signed
//! commits — verified (green), good signature but an untrusted / unknown key (amber), bad or
//! revoked (red) — and Settings → Commit signing (Off / GPG / SSH, signing key, sign commits and
//! tags by default, the SSH allowed signers file), written with `git config`.
//!
//! libgit2 can't verify signatures, so verification runs `git log --no-walk --format=%G?…` on a
//! thread for the rows on screen (only for commits libgit2 says carry a signature), cached per
//! commit until the git config changes.

use crate::app::{Action, RepoTab};
use crate::git::Op;
use crate::theme::{self, pal};
use eframe::egui;
use egui::{pos2, vec2, Color32, FontId, Rect, RichText, Stroke};
use git2::{Oid, Repository};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Commits verified per `git log` call.
const BATCH: usize = 100;

// ---------------------------------------------------------------------------
// Signatures
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// `G`: good signature from a trusted key / allowed signer.
    Verified,
    /// `U`: good signature, but the key's validity is unknown (untrusted, or not an allowed signer).
    Untrusted,
    /// `X` / `Y`: good signature, but it or its key has expired.
    Expired,
    /// `E`: can't be checked (missing key, no allowed signers file, no gpg).
    Unverifiable,
    /// `R`: good signature made by a revoked key.
    Revoked,
    /// `B`: bad signature (the commit was changed after signing, or a forged signature).
    Bad,
}

impl Trust {
    /// From git's `%G?`; `N` (no signature) is `None`.
    pub fn from_code(c: char) -> Option<Trust> {
        Some(match c {
            'G' => Trust::Verified,
            'U' => Trust::Untrusted,
            'X' | 'Y' => Trust::Expired,
            'E' => Trust::Unverifiable,
            'R' => Trust::Revoked,
            'B' => Trust::Bad,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gpg,
    Ssh,
    X509,
    Other,
}

impl Kind {
    /// From the signature block libgit2 extracts.
    pub fn of(signature: &[u8]) -> Kind {
        let head = String::from_utf8_lossy(&signature[..signature.len().min(80)]);
        if head.contains("SSH SIGNATURE") {
            Kind::Ssh
        } else if head.contains("PGP SIGNATURE") {
            Kind::Gpg
        } else if head.contains("SIGNED MESSAGE") {
            Kind::X509
        } else {
            Kind::Other
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Gpg => "GPG",
            Kind::Ssh => "SSH",
            Kind::X509 => "X.509",
            Kind::Other => "Signed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sig {
    pub trust: Trust,
    pub kind: Kind,
    /// `%G?` as git printed it.
    pub code: char,
    /// `%GS`: the signer (GPG user id / SSH principal).
    pub signer: String,
    /// `%GK` / `%GF`: key id or fingerprint.
    pub key: String,
}

impl Sig {
    pub fn color(&self, p: &theme::Palette) -> Color32 {
        match self.trust {
            Trust::Verified => p.green,
            Trust::Untrusted | Trust::Expired | Trust::Unverifiable => p.yellow,
            Trust::Revoked | Trust::Bad => p.red,
        }
    }

    pub fn label(&self) -> &'static str {
        match self.trust {
            Trust::Verified => "Verified",
            Trust::Untrusted => "Signed · key not trusted",
            Trust::Expired => "Signed · expired",
            Trust::Unverifiable => "Signed · can't verify",
            Trust::Revoked => "Revoked key",
            Trust::Bad => "Bad signature",
        }
    }

    /// What it means and what to do about it.
    pub fn explain(&self) -> String {
        let ssh = self.kind == Kind::Ssh;
        let mut s = match (self.trust, ssh) {
            (Trust::Verified, true) => "Good SSH signature from an allowed signer.".to_string(),
            (Trust::Verified, false) => "Good signature from a trusted key.".to_string(),
            (Trust::Untrusted, true) => {
                "Good SSH signature, but the key isn't in your allowed signers file for this \
                 author — add it in Settings → Commit signing to verify it."
                    .to_string()
            }
            (Trust::Untrusted, false) => {
                "Good signature, but you haven't marked the key as trusted \
                 (gpg --edit-key <key> trust)."
                    .to_string()
            }
            (Trust::Expired, _) => {
                "Good signature, but the signature or its key has expired.".to_string()
            }
            (Trust::Unverifiable, true) => {
                "Signed with SSH, but it can't be checked: set up an allowed signers file \
                 (Settings → Commit signing)."
                    .to_string()
            }
            (Trust::Unverifiable, false) => {
                "Signed, but it can't be checked: the signer's public key isn't in your \
                 keyring, or gpg isn't installed."
                    .to_string()
            }
            (Trust::Revoked, _) => "Signed with a key its owner has revoked.".to_string(),
            (Trust::Bad, _) => {
                "The signature doesn't match: the commit was changed after it was signed, or \
                 the signature is forged."
                    .to_string()
            }
        };
        if !self.signer.is_empty() {
            s.push_str(&format!("\nSigner: {}", self.signer));
        }
        if !self.key.is_empty() {
            s.push_str(&format!("\nKey: {}", self.key));
        }
        s
    }
}

/// `git log --format=%H%x00%G?%x00%GS%x00%GK%x00%GF%x1e` output → per commit (code, signer, key).
/// Anything else in the text (gpg / ssh-keygen messages on stderr) is skipped.
pub fn parse_log(text: &str) -> HashMap<Oid, (char, String, String)> {
    let mut out = HashMap::new();
    for rec in text.split('\x1e') {
        let f: Vec<&str> = rec.trim_start_matches(['\n', '\r']).split('\0').collect();
        if f.len() < 5 {
            continue;
        }
        let Ok(oid) = Oid::from_str(f[0].trim()) else {
            continue;
        };
        if f[0].trim().len() < 40 {
            continue;
        }
        let code = f[1].chars().next().unwrap_or('N');
        let key = if f[3].is_empty() { f[4] } else { f[3] };
        out.insert(oid, (code, f[2].to_string(), key.trim().to_string()));
    }
    out
}

/// Verify `oids` in the repository at `dir` (blocking: git, gpg / ssh-keygen). Unsigned → `None`.
pub fn verify(dir: &Path, oids: &[Oid]) -> Vec<(Oid, Option<Sig>)> {
    let Ok(repo) = Repository::open(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut signed: Vec<(Oid, Kind)> = Vec::new();
    for &oid in oids {
        match repo.extract_signature(&oid, None) {
            Ok((sig, _)) => signed.push((oid, Kind::of(&sig))),
            Err(_) => out.push((oid, None)),
        }
    }
    for chunk in signed.chunks(BATCH) {
        let mut args: Vec<String> = [
            "-c",
            "log.showSignature=false",
            "log",
            "--no-walk=unsorted",
            "--format=%H%x00%G?%x00%GS%x00%GK%x00%GF%x1e",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        args.extend(chunk.iter().map(|(o, _)| o.to_string()));
        let res = crate::git::run_git(dir, &args, None);
        let parsed = parse_log(&res.text);
        for (oid, kind) in chunk {
            let (code, signer, key) =
                parsed
                    .get(oid)
                    .cloned()
                    .unwrap_or(('E', String::new(), String::new()));
            // signed (libgit2 found the block) but git says N: it couldn't check it
            let trust = Trust::from_code(code).unwrap_or(Trust::Unverifiable);
            out.push((
                *oid,
                Some(Sig {
                    trust,
                    kind: *kind,
                    code,
                    signer,
                    key,
                }),
            ));
        }
    }
    out
}

type Batch = (u64, Vec<(Oid, Option<Sig>)>);

/// Verified signatures of one repository, filled in on a thread for what's on screen.
#[derive(Default)]
pub struct SigCache {
    /// `None` = unsigned.
    map: HashMap<Oid, Option<Sig>>,
    pending: HashSet<Oid>,
    rx: Option<Receiver<Batch>>,
    /// Bumped by [`Self::clear`]: results of an older run are dropped.
    gen: u64,
    /// Modification times of the git config files the results were made with.
    stamp: u64,
}

impl SigCache {
    /// The signature of a signed commit, once verified.
    pub fn get(&self, oid: Oid) -> Option<&Sig> {
        self.map.get(&oid).and_then(|s| s.as_ref())
    }

    /// Forget everything (keys imported / trust changed): verified again when shown.
    pub fn clear(&mut self) {
        self.map.clear();
        self.pending.clear();
        self.rx = None;
        self.gen += 1;
    }

    /// Ask for these commits (call every frame with the visible ones); also takes finished results.
    pub fn want(
        &mut self,
        dir: &Path,
        git_dir: &Path,
        oids: impl IntoIterator<Item = Oid>,
        ctx: &egui::Context,
    ) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok((gen, list)) => {
                    self.rx = None;
                    for (o, s) in list {
                        self.pending.remove(&o);
                        if gen == self.gen {
                            self.map.insert(o, s);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.pending.clear();
                }
            }
        }
        // signing settings / allowed signers changed: verify again
        let stamp = config_stamp(git_dir);
        if stamp != self.stamp {
            self.stamp = stamp;
            self.clear();
        }
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
            return;
        }
        let mut batch: Vec<Oid> = Vec::new();
        for o in oids {
            if !self.map.contains_key(&o) && !self.pending.contains(&o) && !batch.contains(&o) {
                batch.push(o);
            }
            if batch.len() >= BATCH {
                break;
            }
        }
        if batch.is_empty() {
            return;
        }
        self.pending.extend(batch.iter().copied());
        let (tx, rx) = channel();
        let (dir, ctx, gen) = (dir.to_path_buf(), ctx.clone(), self.gen);
        std::thread::spawn(move || {
            let _ = tx.send((gen, verify(&dir, &batch)));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    /// Dev only: made-up results (screenshots).
    #[cfg(debug_assertions)]
    pub fn insert(&mut self, oid: Oid, sig: Option<Sig>) {
        self.map.insert(oid, sig);
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Changes when one of the git config files changes.
fn config_stamp(git_dir: &Path) -> u64 {
    let mut files = vec![git_dir.join("config")];
    if let Some(h) = home() {
        files.push(h.join(".gitconfig"));
        files.push(h.join(".config/git/config"));
    }
    files
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok()?.modified().ok())
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .fold(0u64, |a, d| {
            a.wrapping_mul(31).wrapping_add(d.as_nanos() as u64)
        })
}

/// Ask for the signatures of the commit list's visible rows (and the selected commit).
pub fn want_visible(ctx: &egui::Context, tab: &mut RepoTab) {
    let wip = usize::from(tab.filtered.is_none() && !tab.status.is_clean());
    let (a, b) = tab.history_range;
    let rows: Vec<Oid> = (a..b)
        .filter_map(|row| row.checked_sub(wip))
        .filter_map(|v| match &tab.filtered {
            Some(f) => f.get(v).copied(),
            None => Some(v),
        })
        .filter_map(|i| tab.commits.get(i).map(|c| c.oid))
        .chain(tab.selected_commit)
        .collect();
    tab.sigs.want(&tab.path, tab.repo.repo.path(), rows, ctx);
}

/// A seal drawn with shapes: ✓ for good signatures, ! when it can't be checked, ✕ for bad ones.
pub fn paint_seal(painter: &egui::Painter, c: egui::Pos2, r: f32, sig: &Sig, p: &theme::Palette) {
    let color = sig.color(p);
    painter.circle_filled(c, r, theme::alpha(color, 0.2));
    painter.circle_stroke(c, r, Stroke::new(1.2, color));
    let s = r / 6.0;
    let stroke = Stroke::new(1.5, color);
    match sig.trust {
        Trust::Bad | Trust::Revoked => {
            painter.line_segment([c + vec2(-2.2, -2.2) * s, c + vec2(2.2, 2.2) * s], stroke);
            painter.line_segment([c + vec2(-2.2, 2.2) * s, c + vec2(2.2, -2.2) * s], stroke);
        }
        Trust::Unverifiable => {
            painter.line_segment([c + vec2(0.0, -3.0) * s, c + vec2(0.0, 0.8) * s], stroke);
            painter.circle_filled(c + vec2(0.0, 2.6) * s, 0.9 * s, color);
        }
        _ => {
            painter.add(egui::Shape::line(
                vec![
                    c + vec2(-2.7, 0.1) * s,
                    c + vec2(-0.7, 2.2) * s,
                    c + vec2(2.8, -2.1) * s,
                ],
                stroke,
            ));
        }
    }
}

/// The seal at the right end of the commit list's Commit column.
pub fn list_icon(ui: &egui::Ui, col: Rect, sig: Option<&Sig>) {
    let Some(sig) = sig else { return };
    if col.width() < 64.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(col.intersect(ui.clip_rect()));
    paint_seal(
        &painter,
        pos2(col.right() - 9.0, col.center().y),
        6.0,
        sig,
        pal(ui),
    );
}

/// "Signature" row of the commit details grid (nothing for unsigned commits).
pub fn detail_row(ui: &mut egui::Ui, tab: &mut RepoTab, oid: Oid) {
    let Some(sig) = tab.sigs.get(oid).cloned() else {
        return;
    };
    let p = pal(ui);
    let color = sig.color(p);
    ui.label(RichText::new("Signature").weak());
    let mut again = false;
    ui.horizontal(|ui| {
        let text = sig.label();
        let g = ui
            .painter()
            .layout_no_wrap(text.to_string(), FontId::proportional(12.0), color);
        let (rect, resp) =
            ui.allocate_exact_size(vec2(g.size().x + 30.0, 20.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 6.0, theme::alpha(color, 0.15));
        painter.rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, theme::alpha(color, 0.5)),
            egui::StrokeKind::Inside,
        );
        paint_seal(
            painter,
            pos2(rect.left() + 11.0, rect.center().y),
            5.5,
            &sig,
            p,
        );
        painter.galley(
            pos2(rect.left() + 21.0, rect.center().y - g.size().y / 2.0),
            g,
            color,
        );
        resp.on_hover_text(sig.explain());
        let who = if sig.signer.is_empty() {
            sig.kind.name().to_string()
        } else {
            format!("{} · {}", sig.kind.name(), sig.signer)
        };
        ui.add(egui::Label::new(RichText::new(who).color(p.subtext)).truncate())
            .on_hover_text(sig.explain());
        if ui
            .small_button("↻")
            .on_hover_text("Check the signatures again (after importing a key or changing trust)")
            .clicked()
        {
            again = true;
        }
    });
    ui.end_row();
    if again {
        tab.sigs.clear();
    }
}

// ---------------------------------------------------------------------------
// Settings → Commit signing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Gpg,
    Ssh,
}

/// `git config` writes for commit signing (`global` = `--global`, else this repository).
#[derive(Clone, Debug, PartialEq)]
pub enum SignOp {
    Apply {
        global: bool,
        /// `None` = signing off.
        format: Option<Format>,
        key: String,
        sign_commits: bool,
        sign_tags: bool,
        allowed_signers: String,
    },
    /// Add `email` + the public key to an allowed signers file (created if needed) and use it.
    AllowSigner {
        global: bool,
        file: String,
        email: String,
        public_key: String,
    },
}

impl SignOp {
    pub fn title(&self) -> String {
        match self {
            SignOp::Apply { format: None, .. } => "Turn commit signing off".into(),
            SignOp::Apply { .. } => "Set up commit signing".into(),
            SignOp::AllowSigner { .. } => "Add an allowed SSH signer".into(),
        }
    }

    /// The git commands (an allowed signers file is written here, on the job thread).
    pub fn steps(&self) -> Result<crate::branchdnd::Steps, String> {
        let config = |global: bool, args: &[&str]| -> (Vec<String>, Option<Vec<u8>>) {
            let mut v = vec!["config".to_string()];
            if global {
                v.push("--global".into());
            }
            v.extend(args.iter().map(|s| s.to_string()));
            (v, None)
        };
        let yes = |b: bool| if b { "true" } else { "false" };
        Ok(match self {
            SignOp::Apply {
                global,
                format: None,
                ..
            } => vec![
                config(*global, &["commit.gpgsign", "false"]),
                config(*global, &["tag.gpgsign", "false"]),
            ],
            SignOp::Apply {
                global,
                format: Some(f),
                key,
                sign_commits,
                sign_tags,
                allowed_signers,
            } => {
                let g = *global;
                let fmt = if *f == Format::Ssh { "ssh" } else { "openpgp" };
                let mut v = vec![config(g, &["gpg.format", fmt])];
                if !key.trim().is_empty() {
                    v.push(config(g, &["user.signingkey", key.trim()]));
                }
                v.push(config(g, &["commit.gpgsign", yes(*sign_commits)]));
                v.push(config(g, &["tag.gpgsign", yes(*sign_tags)]));
                if *f == Format::Ssh && !allowed_signers.trim().is_empty() {
                    v.push(config(
                        g,
                        &["gpg.ssh.allowedSignersFile", allowed_signers.trim()],
                    ));
                }
                v
            }
            SignOp::AllowSigner {
                global,
                file,
                email,
                public_key,
            } => {
                let path = expand_home(file);
                add_allowed_signer(&path, email, public_key)?;
                let p = path.display().to_string();
                vec![config(*global, &["gpg.ssh.allowedSignersFile", &p])]
            }
        })
    }
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(p),
    }
}

/// `ssh-ed25519 AAAA…` from a `user.signingkey` value: a `key::` literal or a public key file.
pub fn public_key(value: &str) -> Option<String> {
    let v = value.trim();
    let text = match v.strip_prefix("key::") {
        Some(k) => k.to_string(),
        None => std::fs::read_to_string(expand_home(v)).ok()?,
    };
    let mut parts = text.lines().next()?.split_whitespace();
    let (t, k) = (parts.next()?, parts.next()?);
    (t.starts_with("ssh-") || t.starts_with("ecdsa-") || t.starts_with("sk-"))
        .then(|| format!("{t} {k}"))
}

/// Does the allowed signers file list this key?
pub fn allowed_has(file: &str, public_key: &str) -> bool {
    std::fs::read_to_string(expand_home(file)).is_ok_and(|t| t.contains(public_key))
}

/// Append `email namespaces="git" key` unless the key is already there.
fn add_allowed_signer(path: &Path, email: &str, public_key: &str) -> Result<(), String> {
    if email.trim().is_empty() {
        return Err("Set your email first (Settings → This repository — author)".into());
    }
    if public_key.trim().is_empty() {
        return Err("Pick an SSH public key first".into());
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    if old
        .lines()
        .any(|l| l.contains(public_key) && l.split_whitespace().next() == Some(email.trim()))
    {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut text = old;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "{} namespaces=\"git\" {}\n",
        email.trim(),
        public_key.trim()
    ));
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `gpg --list-secret-keys --with-colons` → (long key id, user id).
pub fn parse_gpg_keys(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut want_uid = false;
    for line in text.lines() {
        let f: Vec<&str> = line.split(':').collect();
        match f.first() {
            Some(&"sec") if f.len() > 4 => {
                out.push((f[4].to_string(), String::new()));
                want_uid = true;
            }
            Some(&"uid") if want_uid && f.len() > 9 => {
                if let Some(last) = out.last_mut() {
                    last.1 = f[9].to_string();
                }
                want_uid = false;
            }
            _ => {}
        }
    }
    out
}

/// Secret GPG keys (long id, user id), or why they couldn't be listed.
type GpgKeys = Result<Vec<(String, String)>, String>;

fn list_gpg_keys() -> GpgKeys {
    let gpg = crate::desktop::which("gpg").ok_or("gpg isn't installed (GnuPG)")?;
    let mut cmd = std::process::Command::new(gpg);
    cmd.args(["--list-secret-keys", "--keyid-format=long", "--with-colons"]);
    if let Some(p) = crate::shellenv::path() {
        cmd.env("PATH", p);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    Ok(parse_gpg_keys(&String::from_utf8_lossy(&out.stdout)))
}

fn ssh_keys() -> Vec<String> {
    let Some(dir) = home().map(|h| h.join(".ssh")) else {
        return Vec::new();
    };
    let mut v: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "pub"))
                .map(|p| p.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The Commit signing section's fields.
#[derive(Default)]
pub struct SettingsUi {
    /// (repository, global) the fields were read for.
    loaded: Option<(Option<PathBuf>, bool)>,
    /// Git config files' stamp when `email` was read (it changes when the author is saved).
    email_stamp: u64,
    global: bool,
    /// 0 off, 1 GPG, 2 SSH.
    mode: usize,
    key: String,
    sign_commits: bool,
    sign_tags: bool,
    allowed: String,
    email: String,
    gpg_keys: Option<GpgKeys>,
    gpg_rx: Option<Receiver<GpgKeys>>,
    ssh_keys: Vec<String>,
    /// Dev only: scroll the section into view once.
    #[cfg(debug_assertions)]
    pub demo_scroll: bool,
    /// Dev only: start in this mode (1 GPG, 2 SSH).
    #[cfg(debug_assertions)]
    pub demo_mode: Option<usize>,
}

impl SettingsUi {
    fn load(&mut self, repo: Option<&Repository>, global: bool) {
        let cfg = if global {
            git2::Config::open_default().ok()
        } else {
            repo.and_then(|r| r.config().ok())
        };
        let get = |k: &str| {
            cfg.as_ref()
                .and_then(|c| c.get_string(k).ok())
                .unwrap_or_default()
        };
        let flag = |k: &str| {
            cfg.as_ref()
                .and_then(|c| c.get_bool(k).ok())
                .unwrap_or(false)
        };
        self.key = get("user.signingkey");
        self.sign_commits = flag("commit.gpgsign");
        self.sign_tags = flag("tag.gpgsign");
        self.allowed = get("gpg.ssh.allowedSignersFile");
        self.email = get("user.email");
        let on = self.sign_commits || self.sign_tags || !self.key.is_empty();
        self.mode = match (on, get("gpg.format").as_str()) {
            (false, _) => 0,
            (true, "ssh") => 2,
            _ => 1,
        };
        self.ssh_keys = ssh_keys();
    }
}

/// Settings → Commit signing.
pub fn settings_section(
    ui: &mut egui::Ui,
    st: &mut SettingsUi,
    tab: Option<&RepoTab>,
    actions: &mut Vec<Action>,
) {
    let p = pal(ui);
    ui.add_space(8.0);
    let heading = ui.label(
        RichText::new("COMMIT SIGNING")
            .small()
            .strong()
            .color(p.faint),
    );
    #[cfg(debug_assertions)]
    if std::mem::take(&mut st.demo_scroll) {
        heading.scroll_to_me(Some(egui::Align::TOP));
    }
    #[cfg(not(debug_assertions))]
    let _ = heading;
    ui.add_space(2.0);
    let Some(tab) = tab else {
        ui.label(RichText::new("Open a repository to set up commit signing.").color(p.faint));
        return;
    };
    let want = (Some(tab.path.clone()), st.global);
    if st.loaded.as_ref() != Some(&want) {
        st.load(Some(&tab.repo.repo), st.global);
        st.loaded = Some(want);
        st.email_stamp = config_stamp(tab.repo.repo.path());
        #[cfg(debug_assertions)]
        if let Some(m) = st.demo_mode.take() {
            st.mode = m;
            st.key = st.ssh_keys.first().cloned().unwrap_or_default();
        }
    }
    let stamp = config_stamp(tab.repo.repo.path());
    if stamp != st.email_stamp {
        // only the email: the fields being edited stay as typed
        st.email_stamp = stamp;
        st.email = tab
            .repo
            .repo
            .config()
            .and_then(|c| c.get_string("user.email"))
            .unwrap_or_default();
    }
    if let Some(rx) = &st.gpg_rx {
        if let Ok(r) = rx.try_recv() {
            st.gpg_keys = Some(r);
            st.gpg_rx = None;
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
    }
    if st.mode == 1 && st.gpg_keys.is_none() && st.gpg_rx.is_none() {
        let (tx, rx) = channel();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(list_gpg_keys());
            ctx.request_repaint();
        });
        st.gpg_rx = Some(rx);
    }

    egui::Grid::new("settings_grid_sign")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Applies to");
            let mut scope = usize::from(st.global);
            let labels = [format!("{} only", tab.name), "All repositories".into()];
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            // own id scopes: two segmented controls in one grid would share widget ids
            if ui
                .push_id("sign_scope", |ui| theme::segmented(ui, &labels, &mut scope))
                .inner
            {
                st.global = scope == 1;
            }
            ui.end_row();
            ui.label("Signing");
            let was_off = st.mode == 0;
            let picked = ui
                .push_id("sign_mode", |ui| {
                    theme::segmented(ui, &["Off", "GPG", "SSH"], &mut st.mode)
                })
                .inner;
            // turning signing on: sign commits unless told otherwise
            if picked && was_off && !st.sign_commits && !st.sign_tags {
                st.sign_commits = true;
            }
            ui.end_row();
            if st.mode > 0 {
                ui.label("Signing key");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut st.key)
                            .hint_text(if st.mode == 2 {
                                "~/.ssh/id_ed25519.pub"
                            } else {
                                "GPG key id"
                            })
                            .desired_width(230.0),
                    );
                    let pick = ui.button("Pick…");
                    egui::Popup::menu(&pick).show(|ui| {
                        ui.set_min_width(300.0);
                        if st.mode == 2 {
                            if st.ssh_keys.is_empty() {
                                ui.label(RichText::new("No keys in ~/.ssh").color(p.faint));
                            }
                            for k in st.ssh_keys.clone() {
                                if ui.selectable_label(st.key == k, &k).clicked() {
                                    st.key = k;
                                    ui.close();
                                }
                            }
                        } else {
                            match &st.gpg_keys {
                                None => {
                                    ui.add(egui::Spinner::new());
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(e).color(p.red));
                                }
                                Some(Ok(keys)) if keys.is_empty() => {
                                    ui.label(
                                        RichText::new("No secret keys (gpg --full-generate-key)")
                                            .color(p.faint),
                                    );
                                }
                                Some(Ok(keys)) => {
                                    let mut picked = None;
                                    for (id, uid) in keys {
                                        if ui
                                            .selectable_label(st.key == *id, format!("{id}  {uid}"))
                                            .clicked()
                                        {
                                            picked = Some(id.clone());
                                        }
                                    }
                                    if let Some(id) = picked {
                                        st.key = id;
                                        ui.close();
                                    }
                                }
                            }
                        }
                    });
                });
                ui.end_row();
                ui.label("By default");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut st.sign_commits, "Sign commits")
                        .on_hover_text("commit.gpgsign");
                    ui.checkbox(&mut st.sign_tags, "Sign tags")
                        .on_hover_text("tag.gpgsign");
                });
                ui.end_row();
            }
            if st.mode == 2 {
                ui.label("Allowed signers");
                ui.vertical(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut st.allowed)
                            .hint_text("~/.config/git/allowed_signers")
                            .desired_width(300.0),
                    )
                    .on_hover_text("gpg.ssh.allowedSignersFile — whose SSH keys count as verified");
                    let key = public_key(&st.key);
                    let file = if st.allowed.trim().is_empty() {
                        "~/.config/git/allowed_signers".to_string()
                    } else {
                        st.allowed.trim().to_string()
                    };
                    let listed = key.as_deref().is_some_and(|k| allowed_has(&file, k));
                    ui.horizontal(|ui| {
                        if listed {
                            ui.label(
                                RichText::new("✔ Your key is listed: your SSH signatures verify")
                                    .small()
                                    .color(p.green),
                            );
                        } else {
                            ui.label(
                                RichText::new(
                                    "Your key isn't listed: your commits show as unverified",
                                )
                                .small()
                                .color(p.yellow),
                            );
                            let can = key.is_some() && !st.email.trim().is_empty();
                            let r = ui.add_enabled(can, egui::Button::new("Add my key").small());
                            let r = if key.is_none() {
                                r.on_disabled_hover_text("Pick your SSH public key (.pub) first")
                            } else if st.email.trim().is_empty() {
                                r.on_disabled_hover_text(
                                    "Set your email first (author settings above)",
                                )
                            } else {
                                r.on_hover_text(format!(
                                    "Adds “{} namespaces=\"git\" <key>” to {file}",
                                    st.email.trim()
                                ))
                            };
                            if r.clicked() {
                                if let Some(k) = key.clone() {
                                    st.allowed = file.clone();
                                    actions.push(Action::Run(Op::Signing(SignOp::AllowSigner {
                                        global: st.global,
                                        file: file.clone(),
                                        email: st.email.trim().to_string(),
                                        public_key: k,
                                    })));
                                }
                            }
                        }
                    });
                });
                ui.end_row();
            }
        });
    ui.horizontal(|ui| {
        let ok = st.mode == 0 || !st.key.trim().is_empty();
        let r = theme::primary_button(ui, "Save signing settings", ok);
        let r = if ok {
            r
        } else {
            r.on_disabled_hover_text("Pick a signing key first")
        };
        if r.clicked() {
            actions.push(Action::Run(Op::Signing(SignOp::Apply {
                global: st.global,
                format: match st.mode {
                    0 => None,
                    1 => Some(Format::Gpg),
                    _ => Some(Format::Ssh),
                },
                key: st.key.clone(),
                sign_commits: st.sign_commits,
                sign_tags: st.sign_tags,
                allowed_signers: st.allowed.clone(),
            })));
        }
        ui.label(
            RichText::new(if st.global {
                "git config --global"
            } else {
                "git config (this repository)"
            })
            .small()
            .color(p.faint),
        );
    });
}

/// Dev only (`FOXGIT_DEMO=signed`): made-up signatures on the first commits of the list.
#[cfg(debug_assertions)]
pub fn demo(tab: &mut RepoTab) {
    let repo = &tab.repo.repo;
    let mut walk = match repo.revwalk() {
        Ok(w) => w,
        Err(_) => return,
    };
    let _ = walk.push_head();
    let oids: Vec<Oid> = walk.flatten().take(6).collect();
    let fake = |trust, kind, code, signer: &str, key: &str| {
        Some(Sig {
            trust,
            kind,
            code,
            signer: signer.into(),
            key: key.into(),
        })
    };
    let sigs = [
        fake(
            Trust::Verified,
            Kind::Ssh,
            'G',
            "mali@example.com",
            "SHA256:4f2k…Qe8",
        ),
        fake(
            Trust::Untrusted,
            Kind::Gpg,
            'U',
            "Lek <lek@example.com>",
            "3AA5C34371567BD2",
        ),
        None,
        fake(
            Trust::Verified,
            Kind::Gpg,
            'G',
            "Mali <mali@example.com>",
            "9F1C2E3D4B5A6978",
        ),
        fake(
            Trust::Bad,
            Kind::Gpg,
            'B',
            "Krit <krit@example.com>",
            "1234ABCD5678EF90",
        ),
        fake(Trust::Unverifiable, Kind::Ssh, 'E', "", ""),
    ];
    // keep them: a real check would replace them
    tab.sigs.stamp = config_stamp(repo.path());
    for (o, s) in oids.into_iter().zip(sigs) {
        tab.sigs.insert(o, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::run_git;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run_git(dir, &a, None);
        assert!(out.ok, "git {args:?} failed: {}", out.text);
        out.text
    }

    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        fs::write(d.join("a.txt"), "a\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "unsigned"]);
        t
    }

    #[test]
    fn parses_signature_status() {
        let h1 = "a".repeat(40);
        let h2 = "b".repeat(40);
        let h3 = "c".repeat(40);
        let text = format!(
            "{h1}\0G\0Mali <m@x>\0ABCDEF0123456789\0FPR1\x1e\n{h2}\0N\0\0\0\x1e\n{h3}\0U\0k@x\0\0SHA256:xyz\x1e\n\
             error: gpg.ssh.allowedSignersFile needs to be configured"
        );
        let m = parse_log(&text);
        assert_eq!(m.len(), 3);
        let g = &m[&Oid::from_str(&h1).unwrap()];
        assert_eq!(
            g,
            &(
                'G',
                "Mali <m@x>".to_string(),
                "ABCDEF0123456789".to_string()
            )
        );
        assert_eq!(m[&Oid::from_str(&h2).unwrap()].0, 'N');
        // SSH: no %GK, the fingerprint instead
        assert_eq!(m[&Oid::from_str(&h3).unwrap()].2, "SHA256:xyz");
        assert_eq!(Trust::from_code('G'), Some(Trust::Verified));
        assert_eq!(Trust::from_code('U'), Some(Trust::Untrusted));
        assert_eq!(Trust::from_code('Y'), Some(Trust::Expired));
        assert_eq!(Trust::from_code('R'), Some(Trust::Revoked));
        assert_eq!(Trust::from_code('B'), Some(Trust::Bad));
        assert_eq!(Trust::from_code('E'), Some(Trust::Unverifiable));
        assert_eq!(Trust::from_code('N'), None);
        assert_eq!(Kind::of(b"-----BEGIN SSH SIGNATURE-----\nU1NI"), Kind::Ssh);
        assert_eq!(Kind::of(b"-----BEGIN PGP SIGNATURE-----\n"), Kind::Gpg);
    }

    #[test]
    fn parses_gpg_key_list() {
        let text = "sec:u:255:22:ABCDEF1234567890:1600000000:::u:::scESC:::+:::23::0:\n\
                    fpr:::::::::0123456789ABCDEF0123ABCDEF1234567890:\n\
                    grp:::::::::AAAA:\n\
                    uid:u::::1600000000::HASH::Mali <mali@example.com>::::::::::0:\n\
                    uid:u::::1600000000::HASH::Mali (work) <mali@work.example>::::::::::0:\n\
                    ssb:u:255:18:1111222233334444:1600000000::::::e:::+:::23:\n\
                    sec:-:4096:1:0000111122223333:1500000000:::-:::scESC:::+:::23::0:\n\
                    uid:-::::1500000000::HASH::Old <old@example.com>::::::::::0:\n";
        assert_eq!(
            parse_gpg_keys(text),
            vec![
                (
                    "ABCDEF1234567890".to_string(),
                    "Mali <mali@example.com>".to_string()
                ),
                (
                    "0000111122223333".to_string(),
                    "Old <old@example.com>".to_string()
                ),
            ]
        );
    }

    #[test]
    fn signing_config_ops_write_this_repository() {
        let t = repo();
        let d = t.path();
        let op = Op::Signing(SignOp::Apply {
            global: false,
            format: Some(Format::Ssh),
            key: "key::ssh-ed25519 AAAATEST".into(),
            sign_commits: true,
            sign_tags: false,
            allowed_signers: "/tmp/allowed".into(),
        });
        assert_eq!(op.title(), "Set up commit signing");
        let out = op.run(d);
        assert!(out.ok, "{}", out.text);
        assert!(!out.text.contains("--global"));
        let get = |k: &str| git(d, &["config", "--local", "--get", k]);
        assert_eq!(get("gpg.format"), "ssh");
        assert_eq!(get("user.signingkey"), "key::ssh-ed25519 AAAATEST");
        assert_eq!(get("commit.gpgsign"), "true");
        assert_eq!(get("tag.gpgsign"), "false");
        assert_eq!(get("gpg.ssh.allowedSignersFile"), "/tmp/allowed");
        // read back by the settings section
        let mut st = SettingsUi::default();
        st.load(Some(&Repository::open(d).unwrap()), false);
        assert_eq!((st.mode, st.sign_commits, st.sign_tags), (2, true, false));
        let off = Op::Signing(SignOp::Apply {
            global: false,
            format: None,
            key: String::new(),
            sign_commits: true,
            sign_tags: true,
            allowed_signers: String::new(),
        });
        assert!(off.run(d).ok);
        assert_eq!(get("commit.gpgsign"), "false");
        assert_eq!(get("tag.gpgsign"), "false");
        assert_eq!(
            SignOp::Apply {
                global: true,
                format: None,
                key: String::new(),
                sign_commits: false,
                sign_tags: false,
                allowed_signers: String::new(),
            }
            .steps()
            .unwrap()[0]
                .0[..2],
            ["config".to_string(), "--global".to_string()]
        );
    }

    #[test]
    fn allowed_signers_file_is_created_once() {
        let t = repo();
        let d = t.path();
        let file = d.join("conf/allowed_signers");
        let op = || {
            Op::Signing(SignOp::AllowSigner {
                global: false,
                file: file.display().to_string(),
                email: "t@example.com".into(),
                public_key: "ssh-ed25519 AAAAKEY".into(),
            })
        };
        assert!(op().run(d).ok);
        assert!(op().run(d).ok);
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            "t@example.com namespaces=\"git\" ssh-ed25519 AAAAKEY\n"
        );
        assert!(allowed_has(
            &file.display().to_string(),
            "ssh-ed25519 AAAAKEY"
        ));
        let no_email = SignOp::AllowSigner {
            global: false,
            file: file.display().to_string(),
            email: " ".into(),
            public_key: "ssh-ed25519 AAAAKEY".into(),
        };
        assert!(no_email.steps().is_err());
        assert!(!Op::Signing(no_email).run(d).ok);
        assert_eq!(
            public_key("key::ssh-ed25519 AAAAKEY c"),
            Some("ssh-ed25519 AAAAKEY".into())
        );
        assert_eq!(public_key("key::nonsense"), None);
    }

    /// End to end with a throw-away SSH key: sign a commit, then verify it like the history does.
    #[test]
    fn ssh_signed_commit_verifies() {
        if crate::desktop::which("ssh-keygen").is_none() {
            eprintln!("ssh-keygen not found: skipped");
            return;
        }
        let t = repo();
        let d = t.path();
        let key = d.join(".k/id");
        fs::create_dir_all(d.join(".k")).unwrap();
        let ok = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
            .arg(&key)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("ssh-keygen failed: skipped");
            return;
        }
        let pubf = format!("{}.pub", key.display());
        let apply = Op::Signing(SignOp::Apply {
            global: false,
            format: Some(Format::Ssh),
            key: pubf.clone(),
            sign_commits: true,
            sign_tags: false,
            allowed_signers: String::new(),
        });
        assert!(apply.run(d).ok);
        fs::write(d.join("b.txt"), "b\n").unwrap();
        git(d, &["add", "b.txt"]);
        git(d, &["commit", "-q", "-m", "signed"]);
        let signed = Oid::from_str(&git(d, &["rev-parse", "HEAD"])).unwrap();
        let unsigned = Oid::from_str(&git(d, &["rev-parse", "HEAD~1"])).unwrap();

        // no allowed signers yet: signed, but it can't be verified
        let v: HashMap<Oid, Option<Sig>> = verify(d, &[signed, unsigned]).into_iter().collect();
        assert_eq!(v[&unsigned], None);
        let s = v[&signed].clone().expect("signed");
        assert_eq!(s.kind, Kind::Ssh);
        assert_eq!(s.trust, Trust::Unverifiable, "{s:?}");

        // add our key as an allowed signer → verified
        let allowed = d.join(".k/allowed_signers");
        let add = Op::Signing(SignOp::AllowSigner {
            global: false,
            file: allowed.display().to_string(),
            email: "t@example.com".into(),
            public_key: public_key(&pubf).unwrap(),
        });
        let out = add.run(d);
        assert!(out.ok, "{}", out.text);
        let v = verify(d, &[signed]);
        let s = v[0].1.clone().unwrap();
        assert_eq!(s.trust, Trust::Verified, "{s:?}");
        assert_eq!(s.code, 'G');
        assert!(s.key.starts_with("SHA256:"), "{s:?}");

        // a key nobody allowed: good signature, unknown signer
        let other = d.join(".k/other");
        assert!(std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "other", "-f"])
            .arg(&other)
            .status()
            .is_ok_and(|s| s.success()));
        let other_pub = public_key(&format!("{}.pub", other.display())).unwrap();
        fs::write(
            &allowed,
            format!("t@example.com namespaces=\"git\" {other_pub}\n"),
        )
        .unwrap();
        let s = verify(d, &[signed])[0].1.clone().unwrap();
        assert!(matches!(s.trust, Trust::Untrusted), "{s:?}");
    }
}
