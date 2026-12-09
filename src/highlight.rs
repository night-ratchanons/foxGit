//! Syntax highlighting for diffs, file history / blame and the quick-edit window.
//!
//! syntect (pure-Rust `fancy-regex` engine) with bat's syntax set from `two-face`. Scopes are not
//! coloured by a syntect theme: a small built-in theme maps TextMate scopes to a handful of token
//! classes ([`Tok`]), and [`tok_color`] picks the colour per FoxLayers theme, so tokens stay readable
//! on the diff's green / red rows in both the dark and the light palette.
//!
//! Everything heavy runs on worker threads: the syntax set is deserialized once ([`warm_up`] at
//! start), a diff is highlighted once per loaded [`FileDiff`] ([`for_diff`], cached by its
//! signature) and the UI paints plain text until the colours are ready.

use crate::git::{DiffLine, DiffTarget, FileDiff, LineKind};
use eframe::egui::{self, Color32};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};
use syntect::highlighting::{
    Color, HighlightIterator, HighlightState, Highlighter, ScopeSelectors, StyleModifier, Theme,
    ThemeItem, ThemeSettings,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Files bigger than this aren't highlighted as a whole (the diff lines still are).
pub const MAX_FILE: usize = 1024 * 1024;
/// Longer lines are painted plain (and not fed to the parser: minified code is slow to parse).
pub const MAX_LINE: usize = 2000;
/// Highlight jobs running at once.
const MAX_JOBS: usize = 2;
/// Highlighted diffs kept.
const CACHE: usize = 24;

/// What a piece of code is, for colouring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Tok {
    Plain = 0,
    Comment,
    Keyword,
    String,
    Escape,
    Number,
    Constant,
    Type,
    Function,
    Tag,
    Attr,
    Macro,
    Heading,
    Inserted,
    Deleted,
}

impl Tok {
    const ALL: [Tok; 15] = [
        Tok::Plain,
        Tok::Comment,
        Tok::Keyword,
        Tok::String,
        Tok::Escape,
        Tok::Number,
        Tok::Constant,
        Tok::Type,
        Tok::Function,
        Tok::Tag,
        Tok::Attr,
        Tok::Macro,
        Tok::Heading,
        Tok::Inserted,
        Tok::Deleted,
    ];

    fn from_u8(v: u8) -> Tok {
        Tok::ALL.get(v as usize).copied().unwrap_or(Tok::Plain)
    }
}

/// A coloured byte range of one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub tok: Tok,
}

/// Per line: its non-plain spans (`None` = not highlighted).
pub type LineSpans = Option<Box<[Span]>>;

/// Token colour for the dark or light FoxLayers theme (GitHub's Primer code colours — made to be
/// read on green / red diff rows).
pub fn tok_color(tok: Tok, dark: bool, plain: Color32) -> Color32 {
    let c = Color32::from_rgb;
    if dark {
        match tok {
            Tok::Plain => plain,
            Tok::Comment => c(139, 148, 158),
            Tok::Keyword | Tok::Deleted => c(255, 123, 114),
            Tok::String => c(165, 214, 255),
            Tok::Escape | Tok::Number | Tok::Constant | Tok::Attr => c(121, 192, 255),
            Tok::Type => c(255, 166, 87),
            Tok::Function | Tok::Macro => c(210, 168, 255),
            Tok::Tag | Tok::Inserted => c(126, 231, 135),
            Tok::Heading => c(88, 166, 255),
        }
    } else {
        match tok {
            Tok::Plain => plain,
            Tok::Comment => c(110, 119, 129),
            Tok::Keyword | Tok::Deleted => c(207, 34, 46),
            Tok::String => c(10, 48, 105),
            Tok::Escape | Tok::Number | Tok::Constant | Tok::Attr | Tok::Heading => c(5, 80, 174),
            Tok::Type => c(149, 56, 0),
            Tok::Function | Tok::Macro => c(130, 80, 223),
            Tok::Tag | Tok::Inserted => c(17, 99, 41),
        }
    }
}

// ---------------------------------------------------------------------------
// syntax set + theme (loaded once)
// ---------------------------------------------------------------------------

static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
static THEME: OnceLock<Theme> = OnceLock::new();

/// Loads the syntax set (blocking — call it on a worker thread).
fn syntaxes() -> &'static SyntaxSet {
    SYNTAXES.get_or_init(two_face::syntax::extra_newlines)
}

/// Loads the syntax set on a thread so the first diff doesn't wait for it.
pub fn warm_up() {
    std::thread::spawn(|| {
        syntaxes();
        theme();
    });
}

/// Scope selectors → token class. The most specific selector wins (syntect's scoring).
const SCOPES: &[(&str, Tok)] = &[
    ("comment, punctuation.definition.comment", Tok::Comment),
    (
        "string, punctuation.definition.string, string.regexp, markup.raw, markup.inline.raw",
        Tok::String,
    ),
    ("constant.character.escape, constant.other.placeholder", Tok::Escape),
    ("constant.numeric", Tok::Number),
    (
        "constant.language, constant.other, constant.character, support.constant, variable.language",
        Tok::Constant,
    ),
    (
        "keyword, storage, storage.type, storage.modifier, keyword.operator.word, keyword.operator.new, \
         keyword.operator.expression, keyword.operator.logical.python",
        Tok::Keyword,
    ),
    (
        "keyword.operator, punctuation.separator, punctuation.accessor, punctuation.terminator",
        Tok::Plain,
    ),
    (
        "entity.name.function, support.function, variable.function, entity.name.method, \
         meta.function-call.identifier",
        Tok::Function,
    ),
    (
        "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, \
         entity.name.trait, entity.name.interface, entity.name.impl, entity.name.union, \
         entity.other.inherited-class, support.type, support.class, storage.type.primitive, \
         storage.type.numeric, storage.type.string, storage.type.boolean, entity.name.namespace",
        Tok::Type,
    ),
    ("entity.name.tag, punctuation.definition.tag", Tok::Tag),
    (
        "entity.other.attribute-name, support.type.property-name, meta.object-literal.key, \
         meta.mapping.key string, entity.name.key",
        Tok::Attr,
    ),
    (
        "meta.annotation, meta.decorator, entity.name.function.decorator, meta.attribute, \
         entity.name.macro, support.function.macro, meta.preprocessor, keyword.control.directive",
        Tok::Macro,
    ),
    ("markup.heading, entity.name.section, markup.underline.link", Tok::Heading),
    ("markup.inserted", Tok::Inserted),
    ("markup.deleted", Tok::Deleted),
];

fn sentinel(tok: Tok) -> Color {
    Color {
        r: tok as u8,
        g: 0,
        b: 0,
        a: 255,
    }
}

fn theme() -> &'static Theme {
    THEME.get_or_init(|| Theme {
        settings: ThemeSettings {
            foreground: Some(sentinel(Tok::Plain)),
            ..Default::default()
        },
        scopes: SCOPES
            .iter()
            .filter_map(|(sel, tok)| {
                Some(ThemeItem {
                    scope: ScopeSelectors::from_str(sel).ok()?,
                    style: StyleModifier {
                        foreground: Some(sentinel(*tok)),
                        ..Default::default()
                    },
                })
            })
            .collect(),
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// language detection
// ---------------------------------------------------------------------------

/// The syntax for a file, by file name, extension, then first line (shebang, `<?xml` …).
/// `None` for plain text and unknown files.
pub fn detect<'s>(ss: &'s SyntaxSet, path: &str, first_line: &str) -> Option<&'s SyntaxReference> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    let by_name = |n: &str| ss.find_syntax_by_name(n);
    let special = match lower.as_str() {
        "containerfile" => by_name("Dockerfile"),
        "justfile" => by_name("Makefile"),
        "jenkinsfile" => by_name("Groovy"),
        _ if lower.starts_with("dockerfile.") || lower.ends_with(".dockerfile") => {
            by_name("Dockerfile")
        }
        _ if lower.starts_with(".env.") => by_name("DotENV"),
        _ => None,
    };
    let found = special
        // file names some syntaxes claim (Makefile, Cargo.lock, .gitignore, CMakeLists.txt …)
        .or_else(|| ss.find_syntax_by_extension(name))
        .or_else(|| {
            let (_, ext) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty())?;
            let ext = ext.to_ascii_lowercase();
            match ext.as_str() {
                "mjs" | "cjs" => ss.find_syntax_by_extension("js"),
                "jsx" => by_name("TypeScriptReact"),
                "jsonc" | "json5" | "babelrc" | "eslintrc" => by_name("JSON"),
                "h" => by_name("C++"),
                "svelte" => by_name("Svelte").or_else(|| by_name("HTML")),
                "vue" => by_name("Vue Component").or_else(|| by_name("HTML")),
                "txt" | "text" => None,
                e => ss.find_syntax_by_extension(e),
            }
        })
        .or_else(|| ss.find_syntax_by_first_line(first_line));
    found.filter(|s| s.name != "Plain Text")
}

// ---------------------------------------------------------------------------
// highlighting
// ---------------------------------------------------------------------------

/// Highlights consecutive lines of one file (no line endings), carrying the parser state from
/// line to line so multi-line comments and strings come out right. Lines over [`MAX_LINE`]
/// characters are left plain and skipped by the parser.
pub fn highlight_lines<'a>(
    ss: &SyntaxSet,
    syntax: &SyntaxReference,
    lines: impl IntoIterator<Item = &'a str>,
) -> Vec<LineSpans> {
    let hl = Highlighter::new(theme());
    let mut ps = ParseState::new(syntax);
    let mut hs = HighlightState::new(&hl, ScopeStack::new());
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut broken = false;
    for line in lines {
        if broken || line.len() > MAX_LINE * 4 || line.chars().count() > MAX_LINE {
            out.push(None);
            continue;
        }
        buf.clear();
        buf.push_str(line);
        buf.push('\n');
        let Ok(ops) = ps.parse_line(&buf, ss) else {
            // a grammar the regex engine can't run: the rest stays plain
            broken = true;
            out.push(None);
            continue;
        };
        let mut spans: Vec<Span> = Vec::new();
        let mut pos = 0usize;
        for (style, piece) in HighlightIterator::new(&mut hs, &ops, &buf, &hl) {
            let (start, end) = (pos, (pos + piece.len()).min(line.len()));
            pos += piece.len();
            let tok = Tok::from_u8(style.foreground.r);
            if tok == Tok::Plain || end <= start {
                continue;
            }
            match spans.last_mut() {
                Some(last) if last.tok == tok && last.end as usize == start => {
                    last.end = end as u32
                }
                _ => spans.push(Span {
                    start: start as u32,
                    end: end as u32,
                    tok,
                }),
            }
        }
        out.push(Some(spans.into_boxed_slice()));
    }
    out
}

/// Highlights a Markdown code block by its fence language (```` ```rust ````, `ts`, `py` …).
/// `None` while the syntax set is still loading (never blocks: try again on a later frame);
/// empty when highlighting is off, the language is unknown or the block is too big.
pub fn code_block(lang: &str, code: &str) -> Option<Vec<LineSpans>> {
    let ss = SYNTAXES.get()?;
    let lang = lang.trim();
    if lang.is_empty() || !crate::diffopts::get().syntax || code.len() > MAX_FILE {
        return Some(Vec::new());
    }
    let syn = ss
        .find_syntax_by_token(lang)
        .or_else(|| ss.find_syntax_by_name(lang))
        .filter(|s| s.name != "Plain Text");
    Some(match syn {
        Some(syn) => highlight_lines(ss, syn, code.lines()),
        None => Vec::new(),
    })
}

/// Highlights a whole file given as lines (blame). Blocking: call it on a worker thread.
/// Empty when highlighting is off, the language is unknown or the file is too big.
pub fn text_lines(path: &str, lines: &[String]) -> Vec<LineSpans> {
    let size: usize = lines.iter().map(|l| l.len() + 1).sum();
    if !crate::diffopts::get().syntax || size > MAX_FILE {
        return Vec::new();
    }
    let ss = syntaxes();
    let first = lines.first().map(String::as_str).unwrap_or("");
    match detect(ss, path, first) {
        Some(syn) => highlight_lines(ss, syn, lines.iter().map(String::as_str)),
        None => Vec::new(),
    }
}

/// Highlighting of a diff, line by line (aligned with `FileDiff::lines`).
#[derive(Debug, Default)]
pub struct DiffSyntax {
    pub lines: Vec<LineSpans>,
}

impl DiffSyntax {
    pub fn line(&self, i: usize) -> Option<&[Span]> {
        self.lines.get(i).and_then(|l| l.as_deref())
    }
}

/// A cheap identity of a loaded diff (same content → same value), set by `Repo::diff`.
pub fn diff_sig(fd: &FileDiff) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    fd.old_path.hash(&mut h);
    fd.new_path.hash(&mut h);
    for l in &fd.lines {
        (l.kind as u8).hash(&mut h);
        l.old_no.hash(&mut h);
        l.new_no.hash(&mut h);
        l.raw.hash(&mut h);
    }
    h.finish()
}

/// The old and new contents of the diffed file (`None` = that side doesn't exist or can't be
/// read as UTF-8 text under [`MAX_FILE`]).
fn sides(dir: &Path, target: &DiffTarget, fd: &FileDiff) -> (Option<String>, Option<String>) {
    let Ok(repo) = git2::Repository::open(dir) else {
        return (None, None);
    };
    let text = |bytes: &[u8]| {
        (bytes.len() <= MAX_FILE)
            .then(|| std::str::from_utf8(bytes).ok().map(str::to_string))
            .flatten()
    };
    let blob_in = |tree: Option<git2::Tree>, path: &[u8]| -> Option<String> {
        let path = std::str::from_utf8(path).ok()?;
        let id = tree?.get_path(Path::new(path)).ok()?.id();
        text(repo.find_blob(id).ok()?.content())
    };
    let index_blob = |path: &[u8]| -> Option<String> {
        let entry = repo
            .index()
            .ok()?
            .get_path(Path::new(std::str::from_utf8(path).ok()?), 0)?;
        text(repo.find_blob(entry.id).ok()?.content())
    };
    let (old, new) = (&fd.old_path[..], &fd.new_path[..]);
    #[allow(unreachable_patterns)]
    match target {
        DiffTarget::Commit { oid, .. } => {
            let commit = repo.find_commit(*oid).ok();
            let tree = commit.as_ref().and_then(|c| c.tree().ok());
            let parent = commit
                .as_ref()
                .and_then(|c| c.parent(0).ok())
                .and_then(|p| p.tree().ok());
            (blob_in(parent, old), blob_in(tree, new))
        }
        DiffTarget::Staged { .. } => {
            let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            (blob_in(head, old), index_blob(new))
        }
        DiffTarget::Unstaged { .. } => {
            let file = std::str::from_utf8(new)
                .ok()
                .and_then(|p| std::fs::read(dir.join(p)).ok())
                .and_then(|b| text(&b));
            (index_blob(old), file)
        }
        _ => (None, None),
    }
}

/// Highlights the diff's lines: from the whole old / new file when it can be read (correct
/// state at every hunk), otherwise the old side (context + removed) and the new side
/// (context + added) of the diff itself as two line streams. Nothing for non-UTF-8 content.
pub fn compute_diff(
    ss: &SyntaxSet,
    path: &str,
    old: Option<&str>,
    new: Option<&str>,
    lines: &[DiffLine],
) -> DiffSyntax {
    let mut out: Vec<LineSpans> = vec![None; lines.len()];
    if lines.iter().any(|l| std::str::from_utf8(&l.raw).is_err()) {
        return DiffSyntax { lines: out };
    }
    let first = new
        .or(old)
        .and_then(|t| t.lines().next())
        .or_else(|| {
            lines
                .iter()
                .find(|l| matches!(l.kind, LineKind::Context | LineKind::Added))
                .map(|l| l.text.as_str())
        })
        .unwrap_or("");
    let Some(syntax) = detect(ss, path, first) else {
        return DiffSyntax { lines: out };
    };
    let last =
        |f: fn(&DiffLine) -> Option<u32>| lines.iter().filter_map(f).max().unwrap_or(0) as usize;
    let old_side = whole_file(ss, syntax, old, last(|l| l.old_no));
    let new_side = whole_file(ss, syntax, new, last(|l| l.new_no));
    let from = |s: &FileSpans, no: Option<u32>, l: &DiffLine| {
        let (file, spans) = s.as_ref()?;
        let k = (no? as usize).checked_sub(1)?;
        // the file may have changed since the diff was read: only trust identical lines
        (file.get(k)?.trim_end_matches('\r') == l.text)
            .then(|| spans.get(k).cloned().flatten())
            .flatten()
    };
    let mut missing = false;
    for (o, l) in out.iter_mut().zip(lines) {
        *o = match l.kind {
            LineKind::Removed => from(&old_side, l.old_no, l),
            LineKind::Added => from(&new_side, l.new_no, l),
            LineKind::Context => {
                from(&new_side, l.new_no, l).or_else(|| from(&old_side, l.old_no, l))
            }
            LineKind::Hunk | LineKind::Meta => continue,
        };
        missing |= o.is_none();
    }
    if missing {
        for (o, s) in out.iter_mut().zip(streams(ss, syntax, lines)) {
            if o.is_none() {
                *o = s;
            }
        }
    }
    DiffSyntax { lines: out }
}

/// The first `upto` lines of a whole file and their spans.
type FileSpans<'t> = Option<(Vec<&'t str>, Vec<LineSpans>)>;

fn whole_file<'t>(
    ss: &SyntaxSet,
    syntax: &SyntaxReference,
    text: Option<&'t str>,
    upto: usize,
) -> FileSpans<'t> {
    let text = text.filter(|t| t.len() <= MAX_FILE)?;
    let file: Vec<&str> = text.lines().take(upto).collect();
    let spans = highlight_lines(ss, syntax, file.iter().copied());
    Some((file, spans))
}

/// The diff's own lines as two streams: old (context + removed) and new (context + added).
fn streams(ss: &SyntaxSet, syntax: &SyntaxReference, lines: &[DiffLine]) -> Vec<LineSpans> {
    let mut out: Vec<LineSpans> = vec![None; lines.len()];
    for old in [true, false] {
        let keep = |k: LineKind| {
            k == LineKind::Context
                || k == if old {
                    LineKind::Removed
                } else {
                    LineKind::Added
                }
        };
        let idx: Vec<usize> = (0..lines.len()).filter(|&i| keep(lines[i].kind)).collect();
        let spans = highlight_lines(ss, syntax, idx.iter().map(|&i| lines[i].text.as_str()));
        for (i, s) in idx.into_iter().zip(spans) {
            // context lines end up with the new side's colours (when it has some)
            if s.is_some() || out[i].is_none() {
                out[i] = s;
            }
        }
    }
    out
}

#[derive(Default)]
struct Cache {
    done: VecDeque<(u64, Arc<DiffSyntax>)>,
    pending: Vec<u64>,
}

static DIFFS: Mutex<Cache> = Mutex::new(Cache {
    done: VecDeque::new(),
    pending: Vec::new(),
});

/// Highlighting of a loaded diff, or `None` while it's being computed on a thread (the UI
/// paints plain text meanwhile and is repainted when it's ready) or when highlighting is off.
pub fn for_diff(
    ctx: &egui::Context,
    dir: &Path,
    target: &DiffTarget,
    fd: &FileDiff,
) -> Option<Arc<DiffSyntax>> {
    if !crate::diffopts::get().syntax || fd.binary || fd.lines.is_empty() {
        return None;
    }
    let key = {
        let mut h = std::hash::DefaultHasher::new();
        (fd.sig, dir, format!("{target:?}")).hash(&mut h);
        h.finish()
    };
    let mut c = DIFFS.lock().ok()?;
    if let Some(pos) = c.done.iter().position(|(k, _)| *k == key) {
        let hit = c.done.remove(pos)?;
        c.done.push_front(hit.clone());
        return Some(hit.1);
    }
    if c.pending.contains(&key) || c.pending.len() >= MAX_JOBS {
        return None;
    }
    c.pending.push(key);
    drop(c);
    let (dir, target, fd, ctx) = (PathBuf::from(dir), target.clone(), fd.clone(), ctx.clone());
    std::thread::spawn(move || {
        let path = match &target {
            DiffTarget::Commit { path, .. }
            | DiffTarget::Staged { path }
            | DiffTarget::Unstaged { path } => path.clone(),
            #[allow(unreachable_patterns)]
            _ => String::from_utf8_lossy(&fd.new_path).into_owned(),
        };
        // a grammar bug must not take a job slot (or the app) with it: plain text then
        let res = std::panic::catch_unwind(|| {
            let (old, new) = sides(&dir, &target, &fd);
            compute_diff(syntaxes(), &path, old.as_deref(), new.as_deref(), &fd.lines)
        })
        .unwrap_or_default();
        if let Ok(mut c) = DIFFS.lock() {
            c.pending.retain(|k| *k != key);
            c.done.push_front((key, Arc::new(res)));
            c.done.truncate(CACHE);
        }
        ctx.request_repaint();
    });
    None
}

// ---------------------------------------------------------------------------
// quick-edit window: highlight the buffer on a thread, keep showing the last result
// ---------------------------------------------------------------------------

/// (text hash, result's text hash, wrap width bits, dark).
type LayoutKey = (u64, u64, u32, bool);

struct TextResult {
    hash: u64,
    lines: Vec<String>,
    spans: Vec<LineSpans>,
}

/// Highlighting state of an editable text (the quick-edit window).
#[derive(Default)]
pub struct TextHl {
    path: String,
    done: Option<Arc<TextResult>>,
    job: Option<std::sync::mpsc::Receiver<TextResult>>,
    /// Last layout: (text hash, result's text hash, wrap width, dark) → galley.
    memo: Option<(LayoutKey, Arc<egui::Galley>)>,
}

fn text_hash(s: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl TextHl {
    pub fn new(path: &str) -> Self {
        TextHl {
            path: path.to_string(),
            ..Default::default()
        }
    }

    /// The newest finished result, starting a job when it isn't for `text` (one at a time:
    /// typing fast only re-highlights the latest text).
    fn result(&mut self, ctx: &egui::Context, text: &str, hash: u64) -> Option<Arc<TextResult>> {
        if let Some(rx) = &self.job {
            if let Ok(r) = rx.try_recv() {
                self.done = Some(Arc::new(r));
                self.job = None;
            }
        }
        let current = self.done.as_ref().is_some_and(|d| d.hash == hash);
        if !current && self.job.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let (path, owned, ctx) = (self.path.clone(), text.to_string(), ctx.clone());
            std::thread::spawn(move || {
                let lines: Vec<String> = owned.split('\n').map(str::to_string).collect();
                let trimmed: Vec<String> = lines
                    .iter()
                    .map(|l| l.trim_end_matches('\r').to_string())
                    .collect();
                // a grammar bug leaves the text plain (and still answers, so no retry loop)
                let spans =
                    std::panic::catch_unwind(|| text_lines(&path, &trimmed)).unwrap_or_default();
                let _ = tx.send(TextResult { hash, lines, spans });
                ctx.request_repaint();
            });
            self.job = Some(rx);
        }
        self.done.clone()
    }

    /// Layouter for `TextEdit::layouter`: the buffer with token colours (same characters, so
    /// the cursor still matches the text). While a new result is computed, the lines before
    /// and after the edit keep their colours.
    pub fn layout(
        &mut self,
        ui: &egui::Ui,
        text: &str,
        font: egui::FontId,
        wrap: f32,
    ) -> Arc<egui::Galley> {
        let p = crate::theme::pal(ui);
        let hash = text_hash(text);
        let res = if crate::diffopts::get().syntax {
            self.result(ui.ctx(), text, hash)
        } else {
            None
        };
        let key = (
            hash,
            res.as_ref().map_or(0, |r| r.hash ^ 1),
            wrap.to_bits(),
            p.dark,
        );
        if let Some((k, g)) = &self.memo {
            if *k == key {
                return g.clone();
            }
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let map = match &res {
            Some(r) if r.hash == hash => (0..lines.len()).map(Some).collect(),
            Some(r) => reuse_map(&lines, &r.lines),
            None => Vec::new(),
        };
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = wrap;
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                append(&mut job, "\n", &font, p.text);
            }
            let spans = map
                .get(i)
                .copied()
                .flatten()
                .and_then(|j| res.as_ref()?.spans.get(j)?.as_deref())
                .unwrap_or(&[]);
            let mut at = 0usize;
            for s in spans {
                let (a, b) = (s.start as usize, (s.end as usize).min(line.len()));
                if a < at || a >= b || !line.is_char_boundary(a) || !line.is_char_boundary(b) {
                    continue;
                }
                append(&mut job, &line[at..a], &font, p.text);
                append(
                    &mut job,
                    &line[a..b],
                    &font,
                    tok_color(s.tok, p.dark, p.text),
                );
                at = b;
            }
            append(&mut job, &line[at..], &font, p.text);
        }
        let g = ui.fonts_mut(|f| f.layout_job(job));
        self.memo = Some((key, g.clone()));
        g
    }
}

/// For each line of the edited text: the line of the old text it still is (the unchanged
/// lines before and after the edited region), so its old colours can be reused.
fn reuse_map(new: &[&str], old: &[String]) -> Vec<Option<usize>> {
    let pre = new
        .iter()
        .zip(old)
        .take_while(|(a, b)| **a == b.as_str())
        .count();
    let suf = new[pre..]
        .iter()
        .rev()
        .zip(old[pre.min(old.len())..].iter().rev())
        .take_while(|(a, b)| **a == b.as_str())
        .count();
    (0..new.len())
        .map(|i| {
            if i < pre {
                Some(i)
            } else if i >= new.len() - suf {
                Some(i + old.len() - new.len())
            } else {
                None
            }
        })
        .collect()
}

fn append(job: &mut egui::text::LayoutJob, s: &str, font: &egui::FontId, color: Color32) {
    if s.is_empty() {
        return;
    }
    job.append(
        s,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ss() -> &'static SyntaxSet {
        syntaxes()
    }

    #[test]
    fn markdown_code_blocks_by_fence_language() {
        ss();
        let spans = code_block("rust", "pub fn list() {}\nlet x = 1;").expect("loaded");
        assert_eq!(spans.len(), 2);
        let first = spans[0].as_deref().unwrap();
        assert!(first.iter().any(|s| s.tok == Tok::Keyword), "{first:?}");
        assert!(code_block("ts", "const a = 1").unwrap()[0].is_some());
        assert!(
            code_block("", "x").unwrap().is_empty(),
            "no language: plain"
        );
        assert!(code_block("no-such-lang", "x").unwrap().is_empty());
    }

    fn toks(line: &str, spans: &LineSpans) -> Vec<(String, Tok)> {
        spans
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|s| (line[s.start as usize..s.end as usize].to_string(), s.tok))
            .collect()
    }

    #[test]
    fn detects_languages() {
        let name = |path: &str, first: &str| detect(ss(), path, first).map(|s| s.name.clone());
        assert_eq!(name("src/main.rs", "").as_deref(), Some("Rust"));
        assert_eq!(name("web/app.ts", "").as_deref(), Some("TypeScript"));
        assert_eq!(name("web/App.tsx", "").as_deref(), Some("TypeScriptReact"));
        assert_eq!(name("web/App.jsx", "").as_deref(), Some("TypeScriptReact"));
        assert_eq!(name("lib/x.mjs", "").as_deref(), Some("JavaScript"));
        assert_eq!(
            name("pages/index.vue", "").as_deref(),
            Some("Vue Component")
        );
        assert_eq!(name("Cargo.toml", "").as_deref(), Some("TOML"));
        assert_eq!(name("Cargo.lock", "").as_deref(), Some("TOML"));
        assert_eq!(name("Makefile", "").as_deref(), Some("Makefile"));
        assert_eq!(name("docker/Dockerfile", "").as_deref(), Some("Dockerfile"));
        assert_eq!(name(".env.local", "").as_deref(), Some("DotENV"));
        assert_eq!(name("a/b/CMakeLists.txt", "").as_deref(), Some("CMake"));
        assert_eq!(name("include/x.h", "").as_deref(), Some("C++"));
        assert_eq!(name("ci.YML", "").as_deref(), Some("YAML"));
        // shebang when there's no extension
        assert!(name("bin/deploy", "#!/usr/bin/env bash").is_some_and(|n| n.contains("bash")));
        assert_eq!(
            name("bin/tool", "#!/usr/bin/env python3").as_deref(),
            Some("Python")
        );
        // plain text / unknown → nothing
        assert_eq!(name("notes.txt", ""), None);
        assert_eq!(name("LICENSE", "MIT License"), None);
        assert_eq!(name("data.unknownext", ""), None);
    }

    #[test]
    fn spans_cover_the_right_bytes() {
        let rust = ss().find_syntax_by_name("Rust").unwrap();
        let line = "fn main() { let s = \"hi\"; } // done";
        let out = highlight_lines(ss(), rust, [line]);
        let t = toks(line, &out[0]);
        assert!(t.contains(&("fn".into(), Tok::Keyword)), "{t:?}");
        assert!(t.contains(&("main".into(), Tok::Function)), "{t:?}");
        assert!(t.contains(&("let".into(), Tok::Keyword)), "{t:?}");
        assert!(t.contains(&("\"hi\"".into(), Tok::String)), "{t:?}");
        assert!(t.contains(&("// done".into(), Tok::Comment)), "{t:?}");
        // spans are ordered, inside the line, never overlapping
        let s = out[0].as_deref().unwrap();
        assert!(s.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(s
            .iter()
            .all(|x| x.start < x.end && x.end as usize <= line.len()));

        let js = ss().find_syntax_by_name("JavaScript").unwrap();
        let line = "const ราคา = 42; // บาท";
        let out = highlight_lines(ss(), js, [line]);
        let t = toks(line, &out[0]);
        assert!(t.contains(&("const".into(), Tok::Keyword)), "{t:?}");
        assert!(t.contains(&("42".into(), Tok::Number)), "{t:?}");
        assert!(t.contains(&("// บาท".into(), Tok::Comment)), "{t:?}");
    }

    #[test]
    fn multi_line_comments_carry_over() {
        let js = ss().find_syntax_by_name("JavaScript").unwrap();
        let lines = [
            "let a = 1; /* start",
            "still a comment",
            "end */ let b = 2;",
        ];
        let out = highlight_lines(ss(), js, lines);
        assert_eq!(
            toks(lines[1], &out[1]),
            [("still a comment".into(), Tok::Comment)]
        );
        let t = toks(lines[2], &out[2]);
        assert_eq!(t[0], ("end */".into(), Tok::Comment));
        assert!(t.contains(&("let".into(), Tok::Keyword)), "{t:?}");
        // and a multi-line string in Rust
        let rust = ss().find_syntax_by_name("Rust").unwrap();
        let lines = ["let s = \"one", "two\";", "let n = 3;"];
        let out = highlight_lines(ss(), rust, lines);
        assert_eq!(toks(lines[1], &out[1])[0], ("two\"".into(), Tok::String));
        assert!(toks(lines[2], &out[2]).contains(&("3".into(), Tok::Number)));
    }

    fn dl(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: old,
            new_no: new,
            text: text.into(),
            raw: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn diff_uses_whole_files_and_falls_back_to_streams() {
        // line 3 is inside a block comment that starts outside the hunk
        let old = "/* header\nstill comment\nend */\nlet x = 1;\n";
        let new = "/* header\nstill comment\nend */\nlet x = 2;\n";
        let lines = vec![
            dl(LineKind::Hunk, None, None, "@@ -2,3 +2,3 @@"),
            dl(LineKind::Context, Some(2), Some(2), "still comment"),
            dl(LineKind::Context, Some(3), Some(3), "end */"),
            dl(LineKind::Removed, Some(4), None, "let x = 1;"),
            dl(LineKind::Added, None, Some(4), "let x = 2;"),
        ];
        let d = compute_diff(ss(), "a.js", Some(old), Some(new), &lines);
        assert!(d.line(0).is_none());
        let t = |d: &DiffSyntax, i: usize| toks(&lines[i].text, &d.lines[i]);
        assert_eq!(t(&d, 1), [("still comment".into(), Tok::Comment)]);
        assert_eq!(t(&d, 2), [("end */".into(), Tok::Comment)]);
        assert!(t(&d, 3).contains(&("let".into(), Tok::Keyword)));
        assert!(t(&d, 3).contains(&("1".into(), Tok::Number)));
        assert!(t(&d, 4).contains(&("2".into(), Tok::Number)));
        // without the files the state starts at the hunk: the comment isn't known
        let d = compute_diff(ss(), "a.js", None, None, &lines);
        assert!(!t(&d, 1).iter().any(|(_, tok)| *tok == Tok::Comment));

        // streams: old = context + removed, new = context + added, state carried within each
        let lines = vec![
            dl(LineKind::Hunk, None, None, "@@ -1,3 +1,3 @@"),
            dl(LineKind::Context, Some(1), Some(1), "let a = `one"),
            dl(LineKind::Removed, Some(2), None, "two`;"),
            dl(LineKind::Added, None, Some(2), "deux`; let n = 2;"),
            dl(LineKind::Context, Some(3), Some(3), "let b = 3;"),
        ];
        let t = |d: &DiffSyntax, i: usize| toks(&lines[i].text, &d.lines[i]);
        let d = compute_diff(ss(), "a.js", None, None, &lines);
        assert_eq!(t(&d, 2), [("two`".into(), Tok::String)]);
        assert_eq!(t(&d, 3)[0], ("deux`".into(), Tok::String));
        assert!(t(&d, 3).contains(&("2".into(), Tok::Number)));
        assert!(t(&d, 4).contains(&("let".into(), Tok::Keyword)));
        // a file that changed since the diff was read: mismatching lines use the streams
        let d = compute_diff(ss(), "a.js", None, Some("totally\ndifferent\n"), &lines);
        assert_eq!(t(&d, 3)[0], ("deux`".into(), Tok::String));
    }

    #[test]
    fn skips_binary_ish_huge_and_unknown_input() {
        let mut lines = vec![dl(LineKind::Added, None, Some(1), "let x = 1;")];
        lines[0].raw = b"let x = \xff1;".to_vec();
        let d = compute_diff(ss(), "a.rs", None, None, &lines);
        assert!(d.lines.iter().all(Option::is_none), "non-UTF-8 → plain");
        let d = compute_diff(
            ss(),
            "notes.txt",
            None,
            None,
            &[dl(LineKind::Added, None, Some(1), "fn x")],
        );
        assert!(d.lines.iter().all(Option::is_none), "plain text → nothing");
        // a too-long line is plain but the next one is still highlighted
        let rust = ss().find_syntax_by_name("Rust").unwrap();
        let long = format!("let s = \"{}\";", "x".repeat(MAX_LINE + 10));
        let out = highlight_lines(ss(), rust, [long.as_str(), "let n = 1;"]);
        assert!(out[0].is_none());
        assert!(out[1].as_deref().is_some_and(|s| !s.is_empty()));
        // a file over the size limit isn't read whole: the stream fallback still works
        let huge = "x\n".repeat(MAX_FILE);
        let lines = vec![dl(LineKind::Added, None, Some(1), "let n = 1;")];
        let d = compute_diff(ss(), "a.rs", None, Some(&huge), &lines);
        assert!(d.line(0).is_some_and(|s| !s.is_empty()));
        assert!(text_lines("big.rs", &vec!["x".repeat(1000); 2000]).is_empty());
    }

    #[test]
    fn edits_reuse_colours_of_unchanged_lines() {
        let old: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        // a line inserted after "b"
        assert_eq!(
            reuse_map(&["a", "b", "new", "c", "d"], &old),
            [Some(0), Some(1), None, Some(2), Some(3)]
        );
        // "c" deleted
        assert_eq!(
            reuse_map(&["a", "b", "d"], &old),
            [Some(0), Some(1), Some(3)]
        );
        // "b" edited
        assert_eq!(
            reuse_map(&["a", "B", "c", "d"], &old),
            [Some(0), None, Some(2), Some(3)]
        );
        // everything new
        assert_eq!(reuse_map(&["x"], &old), [None]);
    }

    #[test]
    fn colors_differ_from_plain_in_both_themes() {
        for dark in [true, false] {
            let plain = crate::theme::palette(dark).text;
            for t in Tok::ALL.iter().skip(1) {
                assert_ne!(tok_color(*t, dark, plain), plain, "{t:?}");
            }
            assert_eq!(
                Tok::from_u8(*Tok::ALL.last().unwrap() as u8 + 1),
                Tok::Plain
            );
        }
    }
}
