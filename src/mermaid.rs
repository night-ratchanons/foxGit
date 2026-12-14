//! Mermaid diagrams in Markdown: a ```` ```mermaid ```` block drawn natively — no web view, no
//! network, on every platform. Drawn: flowcharts (`flowchart` / `graph`: a layered layout —
//! ranks by longest path, a barycenter order within ranks, curved edges with arrowheads,
//! subgraphs as labelled boxes), sequence diagrams (participants / actors, messages, notes,
//! `loop` / `alt` / `opt` … boxes, `autonumber`), `pie` charts and `xychart-beta` bar / line
//! charts. Any other type is left to the caller (`Shown::Unsupported`), which shows the code.
//!
//! Parsing and layout are pure and unit-tested; [`show`] parses, measures and lays a source
//! out once (cached in egui's temp memory by a hash of the text) and paints it every frame with
//! `theme::pal` colours, at most [`MIN_SCALE`] smaller to fit the width — wider ones scroll
//! sideways. A Source toggle shows the text.

use crate::look::mix;
use crate::theme::{self, pal, Palette};
use eframe::egui;
use egui::epaint::{CubicBezierShape, TextShape};
use egui::text::LayoutJob;
use egui::{pos2, vec2, Align, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

const NODE_FONT: f32 = 13.5;
const EDGE_FONT: f32 = 12.0;
const TITLE_FONT: f32 = 12.5;
const MSG_FONT: f32 = 12.5;
const NOTE_FONT: f32 = 12.0;
/// Node labels wrap at this width.
const WRAP: f32 = 200.0;
const MSG_WRAP: f32 = 300.0;

/// A diagram is drawn at most this much smaller to fit the width; wider ones scroll sideways.
pub const MIN_SCALE: f32 = 0.8;

/// Measures text: (text, font size, wrap width) → its size.
pub type Measure<'a> = &'a dyn Fn(&str, f32, f32) -> Vec2;

/// A parsed diagram.
#[derive(Clone, Debug, PartialEq)]
pub enum Diagram {
    Flow(Flow),
    Seq(Seq),
    Pie(Pie),
    Xy(XyChart),
}

// ---------------------------------------------------------------------------
// Common: lines, labels
// ---------------------------------------------------------------------------

/// The source's lines without `%%` comments / directives and front matter (`--- title: … ---`,
/// whose title is returned), trimmed, blank ones dropped.
fn clean(src: &str) -> (Option<String>, Vec<String>) {
    let all: Vec<&str> = src.lines().collect();
    let mut i = 0;
    let mut title = None;
    while i < all.len() && all[i].trim().is_empty() {
        i += 1;
    }
    if i < all.len() && all[i].trim() == "---" {
        i += 1;
        while i < all.len() && all[i].trim() != "---" {
            if let Some(t) = all[i].trim().strip_prefix("title:") {
                title = Some(label_text(t));
            }
            i += 1;
        }
        i += 1;
    }
    let lines = all[i.min(all.len())..]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .map(str::to_string)
        .collect();
    (title, lines)
}

/// A label as shown: quotes and Markdown-string backticks off, `<br>` = a new line, other tags
/// and Font Awesome icons dropped, entities (`#quot;`, `&amp;`, `#35;`) decoded.
pub fn label_text(s: &str) -> String {
    let mut s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = &s[1..s.len() - 1];
    }
    let s = s.trim();
    let s = s
        .strip_prefix('`')
        .and_then(|x| x.strip_suffix('`'))
        .unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('>') {
            Some(j)
                if after[..j]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '/') =>
            {
                let tag = after[..j].trim_start_matches('/').to_ascii_lowercase();
                if tag.starts_with("br") {
                    out.push('\n');
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let out = decode_entities(&out);
    out.lines()
        .map(|l| {
            l.split(' ')
                .filter(|w| !w.starts_with("fa:fa-") && !w.starts_with("fab:fa-"))
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['#', '&']) {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find(';').filter(|j| (1..=8).contains(j)) {
            let name = &after[..j];
            let ch = match name {
                "quot" => Some('"'),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                n => n
                    .strip_prefix('#')
                    .unwrap_or(n)
                    .parse::<u32>()
                    .ok()
                    .filter(|c| *c >= 32)
                    .and_then(char::from_u32),
            };
            if let Some(c) = ch {
                out.push(c);
                rest = &after[j + 1..];
                continue;
            }
        }
        out.push_str(&rest[i..i + 1]);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The first word and the rest (trimmed).
fn split_word(l: &str) -> (&str, &str) {
    match l.find(char::is_whitespace) {
        Some(i) => (&l[..i], l[i..].trim()),
        None => (l, ""),
    }
}

/// Parse a Mermaid source. `Err` = a diagram type that isn't drawn here (its name), or one with
/// nothing to draw.
pub fn parse(src: &str) -> Result<Diagram, String> {
    let (title, lines) = clean(src);
    let Some(first) = lines.first() else {
        return Err(String::new());
    };
    let word = first
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or("");
    match word {
        "graph" | "flowchart" | "flowchart-elk" => {
            let f = parse_flow(&lines);
            if f.nodes.is_empty() {
                Err(word.into())
            } else {
                Ok(Diagram::Flow(f))
            }
        }
        "sequenceDiagram" => {
            let mut s = parse_seq(&lines[1..]);
            if s.title.is_none() {
                s.title = title;
            }
            if s.actors.is_empty() {
                Err(word.into())
            } else {
                Ok(Diagram::Seq(s))
            }
        }
        "pie" => {
            let mut p = parse_pie(&lines);
            if p.title.is_none() {
                p.title = title;
            }
            if p.slices.iter().all(|(_, v)| *v <= 0.0) {
                Err(word.into())
            } else {
                Ok(Diagram::Pie(p))
            }
        }
        "xychart-beta" | "xychart" => {
            let mut x = parse_xy(&lines);
            if x.title.is_none() {
                x.title = title;
            }
            if x.series.iter().all(|s| s.values.is_empty()) {
                Err(word.into())
            } else {
                Ok(Diagram::Xy(x))
            }
        }
        _ => Err(word.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Flowchart: parsing
// ---------------------------------------------------------------------------

/// Which way a flowchart goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// TD / TB
    Down,
    /// BT
    Up,
    /// LR
    Right,
    /// RL
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeShape {
    /// `[ ]`
    Rect,
    /// `( )`
    Round,
    /// `([ ])`
    Stadium,
    /// `[[ ]]`
    Subroutine,
    /// `[( )]`
    Cylinder,
    /// `(( ))`
    Circle,
    /// `((( )))`
    DoubleCircle,
    /// `> ]`
    Flag,
    /// `{ }`
    Diamond,
    /// `{{ }}`
    Hexagon,
    /// `[/ /]`, `[\ \]`
    Lean,
    /// `[/ \]`, `[\ /]`
    Trapezoid,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub shape: NodeShape,
    /// The subgraph it's in.
    pub group: Option<usize>,
    /// Given a shape / label somewhere (not only named in an edge).
    defined: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Solid,
    Dotted,
    Thick,
    /// `~~~`: placed like an edge, not drawn.
    Hidden,
}

/// An edge's end: `>`, `o`, `x` or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    None,
    Arrow,
    Circle,
    Cross,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub line: LineKind,
    /// At `to`.
    pub head: Head,
    /// At `from` (`<-->`).
    pub tail: Head,
}

/// A subgraph.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub title: String,
    pub parent: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub dir: Dir,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub groups: Vec<Group>,
}

/// One line's statements (split at `;` outside quotes and brackets).
fn statements(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, false, 0);
    for (i, c) in line.char_indices() {
        match c {
            '"' => quote = !quote,
            '[' | '(' | '{' if !quote => depth += 1,
            ']' | ')' | '}' if !quote => depth -= 1,
            ';' if !quote && depth <= 0 => {
                out.push(&line[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&line[start..]);
    out
}

pub fn parse_flow(lines: &[String]) -> Flow {
    let mut f = Flow {
        dir: Dir::Down,
        nodes: Vec::new(),
        edges: Vec::new(),
        groups: Vec::new(),
    };
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut header = true;
    for line in lines {
        for st in statements(line) {
            let s = st.trim();
            if s.is_empty() {
                continue;
            }
            if header {
                header = false;
                let mut w = s.split_whitespace().skip(1);
                f.dir = match w.next().unwrap_or("TD").to_ascii_uppercase().as_str() {
                    "BT" => Dir::Up,
                    "LR" => Dir::Right,
                    "RL" => Dir::Left,
                    _ => Dir::Down,
                };
                continue;
            }
            let (word, rest) = split_word(s);
            match word {
                "subgraph" => {
                    let (id, title) = subgraph_head(rest);
                    f.groups.push(Group {
                        id,
                        title,
                        parent: stack.last().copied(),
                    });
                    stack.push(f.groups.len() - 1);
                    continue;
                }
                "end" => {
                    stack.pop();
                    continue;
                }
                "direction" | "classDef" | "class" | "style" | "linkStyle" | "click" => continue,
                _ if word.starts_with("accTitle") || word.starts_with("accDescr") => continue,
                _ => {}
            }
            chain(&mut f, &mut ids, stack.last().copied(), s);
        }
    }
    resolve_group_refs(&mut f);
    f
}

/// `subgraph id [Title]`, `subgraph "Title"`, `subgraph Title words` → (id, title).
fn subgraph_head(rest: &str) -> (String, String) {
    let rest = rest.trim();
    if let Some(open) = rest.find('[') {
        if rest.ends_with(']') {
            let id = rest[..open].trim();
            let title = label_text(&rest[open + 1..rest.len() - 1]);
            let id = if id.is_empty() {
                title.clone()
            } else {
                id.to_string()
            };
            return (id, title);
        }
    }
    let title = label_text(rest);
    let id = if rest.starts_with('"') {
        title.clone()
    } else {
        rest.to_string()
    };
    (id, title)
}

struct Cur<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Cur<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }
    fn ws(&mut self) {
        let r = self.rest();
        self.i += r.len() - r.trim_start().len();
    }
    fn end(&self) -> bool {
        self.i >= self.s.len()
    }
}

/// `A --> B & C -- text --> D`: nodes joined by links.
fn chain(f: &mut Flow, ids: &mut HashMap<String, usize>, group: Option<usize>, s: &str) {
    let mut c = Cur { s, i: 0 };
    let mut prev = node_group(f, ids, group, &mut c);
    if prev.is_empty() {
        return;
    }
    loop {
        c.ws();
        if c.end() {
            break;
        }
        let Some(link) = link(&mut c) else {
            break;
        };
        c.ws();
        let next = node_group(f, ids, group, &mut c);
        if next.is_empty() {
            break;
        }
        for &a in &prev {
            for &b in &next {
                f.edges.push(Edge {
                    from: a,
                    to: b,
                    ..link.clone()
                });
            }
        }
        prev = next;
    }
}

/// `A & B & C`.
fn node_group(
    f: &mut Flow,
    ids: &mut HashMap<String, usize>,
    group: Option<usize>,
    c: &mut Cur,
) -> Vec<usize> {
    let mut out = Vec::new();
    while let Some(n) = node(f, ids, group, c) {
        out.push(n);
        let save = c.i;
        c.ws();
        if c.rest().starts_with('&') {
            c.i += 1;
            c.ws();
            continue;
        }
        c.i = save;
        break;
    }
    out
}

fn id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || (!c.is_ascii() && !c.is_whitespace())
}

/// A node: its id, then maybe a shape with its label, then maybe `:::class`.
fn node(
    f: &mut Flow,
    ids: &mut HashMap<String, usize>,
    group: Option<usize>,
    c: &mut Cur,
) -> Option<usize> {
    let r = c.rest();
    let chars: Vec<(usize, char)> = r.char_indices().collect();
    let mut len = 0;
    for (k, &(i, ch)) in chars.iter().enumerate() {
        // `my-node`, but not `A-->` / `A-.->`
        let ok = id_char(ch)
            || (ch == '-' && k > 0 && chars.get(k + 1).is_some_and(|(_, n)| id_char(*n)));
        if !ok {
            break;
        }
        len = i + ch.len_utf8();
    }
    if len == 0 {
        return None;
    }
    let id = r[..len].to_string();
    c.i += len;
    let save = c.i;
    c.ws();
    let mut shaped = shape(c);
    if shaped.is_none() {
        c.i = save;
        if c.rest().starts_with("@{") {
            if let Some(end) = c.rest().find('}') {
                let body = &c.rest()[2..end];
                let mut sh = NodeShape::Rect;
                let mut label = None;
                for kv in body.split(',') {
                    if let Some((k, v)) = kv.split_once(':') {
                        match k.trim() {
                            "shape" => sh = shape_named(v.trim()),
                            "label" => label = Some(label_text(v)),
                            _ => {}
                        }
                    }
                }
                c.i += end + 1;
                shaped = Some((sh, label.unwrap_or_else(|| id.clone())));
            }
        }
    }
    if c.rest().starts_with(":::") {
        c.i += 3;
        let r = c.rest();
        c.i += r
            .find(|ch: char| !id_char(ch) && ch != '-')
            .unwrap_or(r.len());
    }
    let ix = *ids.entry(id.clone()).or_insert_with(|| {
        f.nodes.push(Node {
            id: id.clone(),
            label: id.clone(),
            shape: NodeShape::Rect,
            group: None,
            defined: false,
        });
        f.nodes.len() - 1
    });
    let n = &mut f.nodes[ix];
    if let Some((sh, label)) = shaped {
        n.shape = sh;
        n.label = label;
        n.defined = true;
    }
    if n.group.is_none() {
        n.group = group;
    }
    Some(ix)
}

fn shape_named(s: &str) -> NodeShape {
    match s.trim_matches('"') {
        "rounded" | "event" => NodeShape::Round,
        "stadium" | "pill" | "terminal" => NodeShape::Stadium,
        "subproc" | "subprocess" | "fr-rect" | "framed-rectangle" => NodeShape::Subroutine,
        "cyl" | "cylinder" | "database" | "db" => NodeShape::Cylinder,
        "circle" | "circ" | "sm-circ" => NodeShape::Circle,
        "dbl-circ" | "double-circle" => NodeShape::DoubleCircle,
        "diam" | "diamond" | "decision" | "question" => NodeShape::Diamond,
        "hex" | "hexagon" | "prepare" => NodeShape::Hexagon,
        "lean-r" | "lean-l" | "in-out" | "out-in" => NodeShape::Lean,
        "trap-b" | "trap-t" | "priority" | "manual" => NodeShape::Trapezoid,
        "flag" | "odd" => NodeShape::Flag,
        _ => NodeShape::Rect,
    }
}

const SHAPES: [(&str, &str, NodeShape); 12] = [
    ("(((", ")))", NodeShape::DoubleCircle),
    ("((", "))", NodeShape::Circle),
    ("([", "])", NodeShape::Stadium),
    ("[[", "]]", NodeShape::Subroutine),
    ("[(", ")]", NodeShape::Cylinder),
    ("{{", "}}", NodeShape::Hexagon),
    ("[/", "/]", NodeShape::Lean),
    ("[\\", "\\]", NodeShape::Lean),
    ("[", "]", NodeShape::Rect),
    ("(", ")", NodeShape::Round),
    ("{", "}", NodeShape::Diamond),
    (">", "]", NodeShape::Flag),
];

/// Where `close` ends a label that starts `body` (after a quoted label; one-character brackets
/// count nesting).
fn close_at(body: &str, open: &str, close: &str) -> Option<usize> {
    let lead = body.len() - body.trim_start().len();
    let from = if body[lead..].starts_with('"') {
        body[lead + 1..].find('"')? + lead + 2
    } else {
        0
    };
    if open.len() == 1 && open != ">" && from == 0 {
        let (o, cl) = (open.chars().next()?, close.chars().next()?);
        let mut depth = 0;
        for (i, ch) in body.char_indices() {
            if ch == o {
                depth += 1;
            } else if ch == cl {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
        }
        return None;
    }
    body[from..].find(close).map(|k| k + from)
}

/// A shape and its label at the cursor (`[text]`, `((text))`, `{"text"}` …).
fn shape(c: &mut Cur) -> Option<(NodeShape, String)> {
    let r = c.rest();
    for (open, close, sh) in SHAPES {
        if !r.starts_with(open) {
            continue;
        }
        let body = &r[open.len()..];
        let (end, close_len, sh) = if open == "[/" || open == "[\\" {
            let same = close_at(body, open, close);
            let other = close_at(body, open, if open == "[/" { "\\]" } else { "/]" });
            match (same, other) {
                (Some(a), Some(b)) if b < a => (b, 2, NodeShape::Trapezoid),
                (Some(a), _) => (a, 2, sh),
                (None, Some(b)) => (b, 2, NodeShape::Trapezoid),
                (None, None) => continue,
            }
        } else {
            match close_at(body, open, close) {
                Some(e) => (e, close.len(), sh),
                None => continue,
            }
        };
        let label = label_text(&body[..end]);
        c.i += open.len() + end + close_len;
        return Some((sh, label));
    }
    None
}

/// A link at the cursor: `-->`, `---`, `-.->`, `==>`, `~~~`, `--o`, `--x`, `<-->`, with an
/// optional `|label|`, or `-- label -->` / `-. label .->` / `== label ==>`.
fn link(c: &mut Cur) -> Option<Edge> {
    let r = c.rest();
    let b = r.as_bytes();
    let mut i = 0;
    let mut tail = Head::None;
    let is_line = |x: u8| matches!(x, b'-' | b'=' | b'.' | b'~');
    if b.first() == Some(&b'<') {
        tail = Head::Arrow;
        i = 1;
    } else if matches!(b.first(), Some(b'o' | b'x'))
        && b.len() > 2
        && is_line(b[1])
        && is_line(b[2])
    {
        tail = if b[0] == b'o' {
            Head::Circle
        } else {
            Head::Cross
        };
        i = 1;
    }
    let mut label = String::new();
    // the text form: "-- text -->"
    for (open, kind, closers) in [
        ("--", LineKind::Solid, ["-->", "---", "--x", "--o"]),
        ("==", LineKind::Thick, ["==>", "===", "==x", "==o"]),
        ("-.", LineKind::Dotted, [".->", ".-", ".-", ".-"]),
    ] {
        let o = &r[i..];
        if !(o.starts_with(open) && o[2..].starts_with(char::is_whitespace)) {
            continue;
        }
        let body = &o[2..];
        let Some(j) = closers.iter().filter_map(|cl| body.find(cl)).min() else {
            continue;
        };
        label = label_text(&body[..j]);
        let mut k = i + 2 + j;
        while k < b.len() && is_line(b[k]) {
            k += 1;
        }
        let head = end_head(b, &mut k);
        c.i += k;
        return Some(with_label(c, kind, head, tail, label));
    }
    let start = i;
    while i < b.len() && is_line(b[i]) {
        i += 1;
    }
    let body = &r[start..i];
    if body.len() < 2 {
        return None;
    }
    let head = end_head(b, &mut i);
    if head == Head::None && body.len() < 3 {
        return None;
    }
    let kind = if body.contains('=') {
        LineKind::Thick
    } else if body.contains('.') {
        LineKind::Dotted
    } else if body.bytes().all(|x| x == b'~') {
        LineKind::Hidden
    } else {
        LineKind::Solid
    };
    c.i += i;
    label.clear();
    Some(with_label(c, kind, head, tail, label))
}

/// The head after a link's line (`>`, or `o` / `x` before a space or `|`).
fn end_head(b: &[u8], k: &mut usize) -> Head {
    match b.get(*k) {
        Some(b'>') => {
            *k += 1;
            Head::Arrow
        }
        Some(&x @ (b'o' | b'x'))
            if b.get(*k + 1)
                .is_none_or(|n| n.is_ascii_whitespace() || *n == b'|') =>
        {
            *k += 1;
            if x == b'o' {
                Head::Circle
            } else {
                Head::Cross
            }
        }
        _ => Head::None,
    }
}

fn with_label(c: &mut Cur, line: LineKind, head: Head, tail: Head, mut label: String) -> Edge {
    let save = c.i;
    c.ws();
    if let Some(rest) = c.rest().strip_prefix('|') {
        if let Some(end) = rest.find('|') {
            label = label_text(&rest[..end]);
            c.i += end + 2;
        } else {
            c.i = save;
        }
    } else {
        c.i = save;
    }
    Edge {
        from: 0,
        to: 0,
        label,
        line,
        head,
        tail,
    }
}

/// A node named only in edges whose id is a subgraph's stands for that subgraph: its edges go to
/// the subgraph's first node.
fn resolve_group_refs(f: &mut Flow) {
    let n = f.nodes.len();
    let in_group = |f: &Flow, mut g: Option<usize>, target: usize| {
        let mut hops = 0;
        while let Some(x) = g {
            if x == target {
                return true;
            }
            g = f.groups[x].parent;
            hops += 1;
            if hops > f.groups.len() {
                break;
            }
        }
        false
    };
    let mut alias: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if f.nodes[i].defined {
            continue;
        }
        if let Some(g) = f.groups.iter().position(|g| g.id == f.nodes[i].id) {
            alias[i] = (0..n).find(|&j| j != i && in_group(f, f.nodes[j].group, g));
        }
    }
    if alias.iter().all(Option::is_none) {
        return;
    }
    let mut new_ix = vec![usize::MAX; n];
    let mut k = 0;
    for i in 0..n {
        if alias[i].is_none() {
            new_ix[i] = k;
            k += 1;
        }
    }
    let map = |v: usize| new_ix[alias[v].unwrap_or(v)];
    let edges = std::mem::take(&mut f.edges);
    f.edges = edges
        .into_iter()
        .filter_map(|mut e| {
            e.from = map(e.from);
            e.to = map(e.to);
            (e.from != e.to).then_some(e)
        })
        .collect();
    let nodes = std::mem::take(&mut f.nodes);
    f.nodes = nodes
        .into_iter()
        .zip(&alias)
        .filter(|(_, a)| a.is_none())
        .map(|(n, _)| n)
        .collect();
}

// ---------------------------------------------------------------------------
// Flowchart: layout
// ---------------------------------------------------------------------------

const MARGIN: f32 = 10.0;
const NODE_SEP: f32 = 30.0;
const DUMMY_SEP: f32 = 14.0;
const RANK_SEP: f32 = 46.0;
const GROUP_PAD: f32 = 14.0;
const GROUP_TITLE: f32 = 18.0;

/// Sizes of a flowchart's parts: node boxes, their text, edge label boxes (zero = none),
/// subgraph titles.
#[derive(Clone, Debug, Default)]
pub struct FlowSizes {
    pub nodes: Vec<Vec2>,
    pub text: Vec<Vec2>,
    pub labels: Vec<Vec2>,
    pub titles: Vec<Vec2>,
}

/// The box of a node whose label is `t`.
pub fn node_box(shape: NodeShape, t: Vec2) -> Vec2 {
    let (w, h) = (t.x + 28.0, t.y + 18.0);
    let s = match shape {
        NodeShape::Rect | NodeShape::Round => vec2(w, h),
        NodeShape::Stadium => vec2(w + h * 0.4, h),
        NodeShape::Subroutine => vec2(w + 14.0, h),
        NodeShape::Cylinder => vec2(w, h + 14.0),
        NodeShape::Circle => {
            let d = (t.length() + 18.0).max(40.0);
            vec2(d, d)
        }
        NodeShape::DoubleCircle => {
            let d = (t.length() + 28.0).max(48.0);
            vec2(d, d)
        }
        NodeShape::Flag => vec2(w + 12.0, h),
        // the text's box fits in the rhombus: (w/2)/a + (h/2)/b ≤ 1
        NodeShape::Diamond => vec2(t.x * 1.5 + 26.0, t.y * 3.0 + 10.0),
        NodeShape::Hexagon | NodeShape::Lean | NodeShape::Trapezoid => vec2(w + h * 0.6, h),
    };
    match shape {
        NodeShape::Circle | NodeShape::DoubleCircle => s,
        _ => vec2(s.x.max(56.0), s.y.max(36.0)),
    }
}

pub fn flow_sizes(f: &Flow, m: Measure) -> FlowSizes {
    let text: Vec<Vec2> = f
        .nodes
        .iter()
        .map(|n| m(&n.label, NODE_FONT, WRAP))
        .collect();
    FlowSizes {
        nodes: f
            .nodes
            .iter()
            .zip(&text)
            .map(|(n, t)| node_box(n.shape, *t))
            .collect(),
        text,
        labels: f
            .edges
            .iter()
            .map(|e| {
                if e.label.is_empty() || e.line == LineKind::Hidden {
                    Vec2::ZERO
                } else {
                    m(&e.label, EDGE_FONT, WRAP * 0.8) + vec2(10.0, 4.0)
                }
            })
            .collect(),
        titles: f
            .groups
            .iter()
            .map(|g| m(&g.title, TITLE_FONT, f32::INFINITY))
            .collect(),
    }
}

/// Where a flowchart's parts go (top-left at 0, 0; at scale 1).
#[derive(Clone, Debug, Default)]
pub struct FlowLayout {
    pub nodes: Vec<Rect>,
    pub edges: Vec<Route>,
    /// Subgraph boxes (None = empty).
    pub groups: Vec<Option<Rect>>,
    pub size: Vec2,
}

/// An edge's way: from the source's side to the target's, through the ranks between.
#[derive(Clone, Debug, Default)]
pub struct Route {
    pub points: Vec<Pos2>,
    /// Its label's box, on the line.
    pub label: Option<Rect>,
    /// From a node back to itself: a loop on its right (`points` = where it leaves / returns).
    pub self_loop: bool,
    /// The curve leaves and enters vertically (TD / BT), else horizontally.
    pub vertical: bool,
}

/// Edges that point back up (cycles), found by a depth-first walk.
fn back_edges(n: usize, edges: &[(usize, usize)]) -> Vec<bool> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (k, &(a, b)) in edges.iter().enumerate() {
        if a != b {
            out[a].push(k);
        }
    }
    let mut state = vec![0u8; n];
    let mut back = vec![false; edges.len()];
    // from the nodes in the order they're written (people write flows from their start)
    for r in 0..n {
        if state[r] != 0 {
            continue;
        }
        state[r] = 1;
        let mut stack: Vec<(usize, usize)> = vec![(r, 0)];
        while let Some(top) = stack.last_mut() {
            let v = top.0;
            if top.1 < out[v].len() {
                let e = out[v][top.1];
                top.1 += 1;
                let w = edges[e].1;
                match state[w] {
                    0 => {
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    1 => back[e] = true,
                    _ => {}
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    back
}

/// Ranks by longest path (`minlen` ranks per edge); sources sit just above their first
/// successor rather than all at the top.
pub fn ranks(n: usize, edges: &[(usize, usize)], back: &[bool], minlen: usize) -> Vec<usize> {
    let dag: Vec<(usize, usize)> = edges
        .iter()
        .zip(back)
        .filter(|((a, b), _)| a != b)
        .map(|(&(a, b), &r)| if r { (b, a) } else { (a, b) })
        .collect();
    let mut indeg = vec![0usize; n];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in &dag {
        indeg[b] += 1;
        out[a].push(b);
    }
    let mut queue: VecDeque<usize> = (0..n).filter(|v| indeg[*v] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(v) = queue.pop_front() {
        order.push(v);
        for &w in &out[v] {
            indeg[w] -= 1;
            if indeg[w] == 0 {
                queue.push_back(w);
            }
        }
    }
    let mut rank = vec![0usize; n];
    for &v in &order {
        for &w in &out[v] {
            rank[w] = rank[w].max(rank[v] + minlen);
        }
    }
    let mut has_in = vec![false; n];
    for &(_, b) in &dag {
        has_in[b] = true;
    }
    for &v in &order {
        if !has_in[v] && !out[v].is_empty() {
            let m = out[v].iter().map(|w| rank[*w]).min().unwrap_or(0);
            rank[v] = rank[v].max(m.saturating_sub(minlen));
        }
    }
    rank
}

fn group_path(f: &Flow, v: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut g = f.nodes[v].group;
    while let Some(x) = g {
        if out.contains(&x) {
            break;
        }
        out.push(x);
        g = f.groups[x].parent;
    }
    out.reverse();
    out
}

fn common_prefix<'a>(a: &'a [usize], b: &[usize]) -> &'a [usize] {
    let k = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    &a[..k]
}

/// A rank's nodes sorted by `key`, the members of each subgraph kept together (by their mean).
fn arrange(items: Vec<usize>, depth: usize, paths: &[Vec<usize>], key: &[f32]) -> Vec<usize> {
    let mut blocks: Vec<(f32, Vec<usize>)> = Vec::new();
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for v in items {
        match paths[v].get(depth) {
            None => blocks.push((key[v], vec![v])),
            Some(&g) => match groups.iter_mut().find(|(x, _)| *x == g) {
                Some((_, m)) => m.push(v),
                None => groups.push((g, vec![v])),
            },
        }
    }
    for (_, members) in groups {
        let k = members.iter().map(|v| key[*v]).sum::<f32>() / members.len() as f32;
        blocks.push((k, arrange(members, depth + 1, paths, key)));
    }
    blocks.sort_by(|a, b| a.0.total_cmp(&b.0));
    blocks.into_iter().flat_map(|(_, v)| v).collect()
}

/// Edge crossings between neighbouring ranks.
fn crossings(layers: &[Vec<usize>], down: &[Vec<usize>], pos: &[f32]) -> usize {
    let mut n = 0;
    for l in layers {
        let segs: Vec<(f32, f32)> = l
            .iter()
            .flat_map(|&u| down[u].iter().map(move |&v| (pos[u], pos[v])))
            .collect();
        for i in 0..segs.len() {
            for j in i + 1..segs.len() {
                if (segs[i].0 - segs[j].0) * (segs[i].1 - segs[j].1) < 0.0 {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Order within ranks: barycenter sweeps down and up, keeping the order with fewest crossings.
fn order_layers(
    layers: &mut [Vec<usize>],
    up: &[Vec<usize>],
    down: &[Vec<usize>],
    paths: &[Vec<usize>],
) {
    let mut pos = vec![0.0f32; up.len()];
    let index = |layers: &[Vec<usize>], pos: &mut [f32]| {
        for l in layers {
            for (i, &v) in l.iter().enumerate() {
                pos[v] = i as f32;
            }
        }
    };
    index(layers, &mut pos);
    for l in layers.iter_mut() {
        *l = arrange(std::mem::take(l), 0, paths, &pos);
    }
    index(layers, &mut pos);
    let mut best = layers.to_vec();
    let mut best_n = crossings(layers, down, &pos);
    let nr = layers.len();
    for it in 0..24 {
        if best_n == 0 {
            break;
        }
        let downward = it % 2 == 0;
        let rs: Vec<usize> = if downward {
            (1..nr).collect()
        } else {
            (0..nr.saturating_sub(1)).rev().collect()
        };
        for r in rs {
            let nb = if downward { up } else { down };
            let mut bary = pos.clone();
            for &v in &layers[r] {
                if !nb[v].is_empty() {
                    bary[v] = nb[v].iter().map(|u| pos[*u]).sum::<f32>() / nb[v].len() as f32;
                }
            }
            layers[r] = arrange(std::mem::take(&mut layers[r]), 0, paths, &bary);
            for (i, &v) in layers[r].iter().enumerate() {
                pos[v] = i as f32;
            }
        }
        let c = crossings(layers, down, &pos);
        if c < best_n {
            best_n = c;
            best = layers.to_vec();
        }
    }
    layers.clone_from_slice(&best);
}

/// Positions as close to `want` as the order and the separations allow (least squares:
/// isotonic regression by pooling adjacent violators).
pub fn place(want: &[f32], seps: &[f32]) -> Vec<f32> {
    let n = want.len();
    let mut off = vec![0.0f32; n];
    for i in 1..n {
        off[i] = off[i - 1] + seps[i - 1];
    }
    // (sum of targets, count)
    let mut blocks: Vec<(f32, usize)> = Vec::new();
    for i in 0..n {
        blocks.push((want[i] - off[i], 1));
        while blocks.len() >= 2 {
            let (s2, c2) = blocks[blocks.len() - 1];
            let (s1, c1) = blocks[blocks.len() - 2];
            if s1 / c1 as f32 > s2 / c2 as f32 {
                blocks.pop();
                blocks.pop();
                blocks.push((s1 + s2, c1 + c2));
            } else {
                break;
            }
        }
    }
    let mut out = Vec::with_capacity(n);
    for (s, c) in blocks {
        for _ in 0..c {
            out.push(s / c as f32);
        }
    }
    out.iter().zip(&off).map(|(y, o)| y + o).collect()
}

/// Whether edges can leave a node of this shape anywhere along a side (else from its tip).
fn flat_sides(shape: NodeShape, horizontal: bool) -> bool {
    match shape {
        NodeShape::Circle | NodeShape::DoubleCircle | NodeShape::Diamond => false,
        NodeShape::Hexagon => !horizontal,
        _ => true,
    }
}

/// Lay a flowchart out: ranks, order, positions, edge routes, subgraph boxes.
pub fn layout_flow(f: &Flow, z: &FlowSizes) -> FlowLayout {
    let n = f.nodes.len();
    let horizontal = matches!(f.dir, Dir::Right | Dir::Left);
    // in "order axis × rank axis" terms (x × y for TD)
    let flip = |v: Vec2| if horizontal { vec2(v.y, v.x) } else { v };
    let pairs: Vec<(usize, usize)> = f.edges.iter().map(|e| (e.from, e.to)).collect();
    let back = back_edges(n, &pairs);
    let minlen = if z.labels.iter().any(|l| l.x > 0.0) {
        2
    } else {
        1
    };
    let rank = ranks(n, &pairs, &back, minlen);
    let paths: Vec<Vec<usize>> = (0..n).map(|v| group_path(f, v)).collect();

    // the layered graph: the nodes, then a dummy for every rank an edge passes
    let mut l_rank: Vec<usize> = rank.clone();
    let mut l_size: Vec<Vec2> = (0..n).map(|v| flip(z.nodes[v])).collect();
    let mut l_path: Vec<Vec<usize>> = paths.clone();
    let mut chains: Vec<Vec<usize>> = Vec::with_capacity(pairs.len());
    let mut label_of: Vec<Option<usize>> = vec![None; pairs.len()];
    for (k, &(a0, b0)) in pairs.iter().enumerate() {
        if a0 == b0 {
            chains.push(vec![a0]);
            continue;
        }
        let (a, b) = if back[k] { (b0, a0) } else { (a0, b0) };
        let common = common_prefix(&paths[a], &paths[b]).to_vec();
        let (ra, rb) = (rank[a], rank[b]);
        let mid = (ra + rb) / 2;
        let mut chain = vec![a];
        for r in ra + 1..rb {
            let lab = z.labels[k].x > 0.0 && r == mid;
            l_rank.push(r);
            l_size.push(if lab { flip(z.labels[k]) } else { Vec2::ZERO });
            l_path.push(common.clone());
            if lab {
                label_of[k] = Some(l_rank.len() - 1);
            }
            chain.push(l_rank.len() - 1);
        }
        chain.push(b);
        chains.push(chain);
    }
    let nl = l_rank.len();
    let real = |v: usize| v < n;
    let nr = l_rank.iter().max().map_or(1, |r| r + 1);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); nr];
    for (i, r) in l_rank.iter().enumerate() {
        layers[*r].push(i);
    }
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); nl];
    let mut down: Vec<Vec<usize>> = vec![Vec::new(); nl];
    for c in &chains {
        for w in c.windows(2) {
            down[w[0]].push(w[1]);
            up[w[1]].push(w[0]);
        }
    }
    order_layers(&mut layers, &up, &down, &l_path);

    // along the order axis
    let side_pad = if horizontal {
        GROUP_PAD + GROUP_TITLE
    } else {
        GROUP_PAD
    };
    let sep = |a: usize, b: usize| -> f32 {
        let base = if real(a) && real(b) {
            NODE_SEP
        } else {
            DUMMY_SEP
        };
        let c = common_prefix(&l_path[a], &l_path[b]).len();
        let k = (l_path[a].len() - c) + (l_path[b].len() - c);
        (l_size[a].x + l_size[b].x) / 2.0 + base + k as f32 * side_pad
    };
    let mut x = vec![0.0f32; nl];
    for l in &layers {
        let mut cur = 0.0;
        for (i, &v) in l.iter().enumerate() {
            if i > 0 {
                cur += sep(l[i - 1], v);
            }
            x[v] = cur;
        }
    }
    for it in 0..12 {
        let (use_up, use_down) = match it % 3 {
            0 => (true, false),
            1 => (false, true),
            _ => (true, true),
        };
        let rs: Vec<usize> = if use_down && !use_up {
            (0..nr).rev().collect()
        } else {
            (0..nr).collect()
        };
        for r in rs {
            let l = &layers[r];
            if l.is_empty() {
                continue;
            }
            let want: Vec<f32> = l
                .iter()
                .map(|&v| {
                    let mut s = 0.0;
                    let mut c = 0;
                    if use_up {
                        for u in &up[v] {
                            s += x[*u];
                            c += 1;
                        }
                    }
                    if use_down {
                        for u in &down[v] {
                            s += x[*u];
                            c += 1;
                        }
                    }
                    if c == 0 {
                        x[v]
                    } else {
                        s / c as f32
                    }
                })
                .collect();
            let seps: Vec<f32> = l.windows(2).map(|w| sep(w[0], w[1])).collect();
            for (&v, xv) in l.iter().zip(place(&want, &seps)) {
                x[v] = xv;
            }
        }
    }

    // along the rank axis: band heights, room for subgraph titles and padding
    let rank_h: Vec<f32> = layers
        .iter()
        .map(|l| l.iter().map(|&v| l_size[v].y).fold(0.0, f32::max))
        .collect();
    let title_pad = if horizontal {
        GROUP_PAD
    } else {
        GROUP_PAD + GROUP_TITLE
    };
    let ng = f.groups.len();
    let mut gmin = vec![usize::MAX; ng];
    let mut gmax = vec![0usize; ng];
    for v in 0..n {
        for &g in &paths[v] {
            gmin[g] = gmin[g].min(rank[v]);
            gmax[g] = gmax[g].max(rank[v]);
        }
    }
    let mut before = vec![0usize; nr];
    let mut after = vec![0usize; nr];
    for v in 0..n {
        let r = rank[v];
        before[r] = before[r].max(paths[v].iter().filter(|g| gmin[**g] == r).count());
        after[r] = after[r].max(paths[v].iter().filter(|g| gmax[**g] == r).count());
    }
    let gap = if minlen == 2 {
        RANK_SEP / 2.0
    } else {
        RANK_SEP
    };
    let mut top = vec![0.0f32; nr];
    for r in 1..nr {
        top[r] = top[r - 1] + rank_h[r - 1] + gap + (after[r - 1] + before[r]) as f32 * title_pad;
    }
    let cy = |v: usize| top[l_rank[v]] + rank_h[l_rank[v]] / 2.0;

    // where edges leave / enter a node: spread along its side, ordered by where they go
    let mut start_off = vec![0.0f32; chains.len()];
    let mut end_off = vec![0.0f32; chains.len()];
    for v in 0..n {
        if !flat_sides(f.nodes[v].shape, horizontal) {
            continue;
        }
        let w = l_size[v].x;
        let mut outs: Vec<(f32, usize)> = chains
            .iter()
            .enumerate()
            .filter(|(_, c)| c.len() > 1 && c[0] == v)
            .map(|(k, c)| (x[c[1]], k))
            .collect();
        let mut ins: Vec<(f32, usize)> = chains
            .iter()
            .enumerate()
            .filter(|(_, c)| c.len() > 1 && c[c.len() - 1] == v)
            .map(|(k, c)| (x[c[c.len() - 2]], k))
            .collect();
        for (list, offs) in [(&mut outs, &mut start_off), (&mut ins, &mut end_off)] {
            if list.len() < 2 {
                continue;
            }
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let m = list.len() as f32;
            let step = (w * 0.6 / (m - 1.0)).min(18.0);
            for (i, (_, k)) in list.iter().enumerate() {
                offs[*k] = (i as f32 - (m - 1.0) / 2.0) * step;
            }
        }
    }

    let to_screen = |q: Pos2| match f.dir {
        Dir::Down => q,
        Dir::Up => pos2(q.x, -q.y),
        Dir::Right => pos2(q.y, q.x),
        Dir::Left => pos2(-q.y, q.x),
    };
    let mut nodes: Vec<Rect> = (0..n)
        .map(|v| Rect::from_center_size(to_screen(pos2(x[v], cy(v))), z.nodes[v]))
        .collect();
    let mut routes: Vec<Route> = Vec::with_capacity(chains.len());
    for (k, c) in chains.iter().enumerate() {
        if c.len() == 1 {
            let r = nodes[c[0]];
            let (a, b) = (
                pos2(r.right(), r.center().y - 7.0),
                pos2(r.right(), r.center().y + 7.0),
            );
            let label = (z.labels[k].x > 0.0).then(|| {
                Rect::from_min_size(
                    pos2(r.right() + 36.0, r.center().y - z.labels[k].y / 2.0),
                    z.labels[k],
                )
            });
            routes.push(Route {
                points: vec![a, b],
                label,
                self_loop: true,
                vertical: !horizontal,
            });
            continue;
        }
        let (a, b) = (c[0], c[c.len() - 1]);
        let mut pts = vec![pos2(x[a] + start_off[k], cy(a) + l_size[a].y / 2.0)];
        for &d in &c[1..c.len() - 1] {
            pts.push(pos2(x[d], cy(d)));
        }
        pts.push(pos2(x[b] + end_off[k], cy(b) - l_size[b].y / 2.0));
        let mut pts: Vec<Pos2> = pts.into_iter().map(to_screen).collect();
        if back[k] {
            pts.reverse();
        }
        let label =
            label_of[k].map(|d| Rect::from_center_size(to_screen(pos2(x[d], cy(d))), z.labels[k]));
        routes.push(Route {
            points: pts,
            label,
            self_loop: false,
            vertical: !horizontal,
        });
    }

    // subgraph boxes: inner ones first
    let mut groups: Vec<Option<Rect>> = vec![None; ng];
    for g in (0..ng).rev() {
        let mut r = Rect::NOTHING;
        for v in 0..n {
            if f.nodes[v].group == Some(g) {
                r = r.union(nodes[v]);
            }
        }
        for h in 0..ng {
            if f.groups[h].parent == Some(g) {
                if let Some(cr) = groups[h] {
                    r = r.union(cr);
                }
            }
        }
        if !r.is_positive() {
            continue;
        }
        let mut r = Rect::from_min_max(
            r.min - vec2(GROUP_PAD, GROUP_PAD + GROUP_TITLE),
            r.max + vec2(GROUP_PAD, GROUP_PAD),
        );
        let tw = z.titles.get(g).map_or(0.0, |t| t.x) + 2.0 * GROUP_PAD;
        if r.width() < tw {
            r = r.expand2(vec2((tw - r.width()) / 2.0, 0.0));
        }
        groups[g] = Some(r);
    }

    // to the origin
    let mut bb = Rect::NOTHING;
    for r in &nodes {
        bb = bb.union(*r);
    }
    for r in groups.iter().flatten() {
        bb = bb.union(*r);
    }
    for rt in &routes {
        for q in &rt.points {
            bb.extend_with(*q);
        }
        if let Some(l) = rt.label {
            bb = bb.union(l);
        }
        if rt.self_loop {
            if let Some(q) = rt.points.first() {
                bb.extend_with(*q + vec2(34.0, 0.0));
            }
        }
    }
    if !bb.is_positive() {
        bb = Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0));
    }
    let shift = vec2(MARGIN, MARGIN) - bb.min.to_vec2();
    for r in &mut nodes {
        *r = r.translate(shift);
    }
    for r in groups.iter_mut().flatten() {
        *r = r.translate(shift);
    }
    for rt in &mut routes {
        for q in &mut rt.points {
            *q += shift;
        }
        if let Some(l) = &mut rt.label {
            *l = l.translate(shift);
        }
    }
    FlowLayout {
        nodes,
        edges: routes,
        groups,
        size: bb.size() + vec2(2.0 * MARGIN, 2.0 * MARGIN),
    }
}

// ---------------------------------------------------------------------------
// Sequence diagrams
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Actor {
    pub id: String,
    pub label: String,
    /// `actor` (a stick figure) rather than `participant` (a box).
    pub person: bool,
}

/// A message's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    /// `->>`
    Arrow,
    /// `->`
    Open,
    /// `-x`
    Cross,
    /// `-)`
    Async,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteSide {
    Over,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Msg {
        from: usize,
        to: usize,
        text: String,
        dotted: bool,
        tip: Tip,
    },
    Note {
        left: usize,
        right: usize,
        side: NoteSide,
        text: String,
    },
    /// `loop` / `alt` / `opt` / `par` / `critical` / `break` / `rect` and its label.
    Open {
        kind: String,
        label: String,
    },
    /// `else` / `and` / `option`.
    Else {
        label: String,
    },
    Close,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Seq {
    pub actors: Vec<Actor>,
    pub items: Vec<Item>,
    /// `autonumber`
    pub numbered: bool,
    pub title: Option<String>,
}

fn actor_ix(s: &mut Seq, id: &str) -> usize {
    let id = id.trim().trim_matches('"');
    if let Some(i) = s.actors.iter().position(|a| a.id == id) {
        return i;
    }
    s.actors.push(Actor {
        id: id.to_string(),
        label: label_text(id),
        person: false,
    });
    s.actors.len() - 1
}

pub fn parse_seq(lines: &[String]) -> Seq {
    let mut s = Seq::default();
    // open `box`es (true) and blocks (false)
    let mut open: Vec<bool> = Vec::new();
    for l in lines {
        let l = l.trim().trim_end_matches(';');
        let (word, rest) = split_word(l);
        match word {
            "participant" | "actor" | "create" => {
                let (word, rest) = if word == "create" {
                    split_word(rest)
                } else {
                    (word, rest)
                };
                let (id, label) = match rest.split_once(" as ") {
                    Some((id, label)) => (id.trim(), label_text(label)),
                    None => (rest.trim(), label_text(rest)),
                };
                if id.is_empty() {
                    continue;
                }
                let i = actor_ix(&mut s, id);
                s.actors[i].label = label;
                s.actors[i].person = word == "actor";
            }
            "autonumber" => s.numbered = true,
            "title" | "title:" => s.title = Some(label_text(rest.trim_start_matches(':'))),
            "box" => open.push(true),
            "loop" | "alt" | "opt" | "par" | "critical" | "break" | "rect" => {
                open.push(false);
                s.items.push(Item::Open {
                    kind: word.to_string(),
                    label: if word == "rect" {
                        String::new()
                    } else {
                        label_text(rest)
                    },
                });
            }
            "else" | "and" | "option" => s.items.push(Item::Else {
                label: label_text(rest),
            }),
            "end" => {
                if open.pop() == Some(false) {
                    s.items.push(Item::Close);
                }
            }
            "Note" | "note" => {
                let (head, text) = rest.split_once(':').unwrap_or((rest, ""));
                let head = head.trim();
                let (side, who) = if let Some(w) = head.strip_prefix("right of") {
                    (NoteSide::Right, w)
                } else if let Some(w) = head.strip_prefix("left of") {
                    (NoteSide::Left, w)
                } else if let Some(w) = head.strip_prefix("over") {
                    (NoteSide::Over, w)
                } else {
                    continue;
                };
                let names: Vec<&str> = who
                    .split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .collect();
                let Some(first) = names.first() else {
                    continue;
                };
                let a = actor_ix(&mut s, first);
                let b = names.get(1).map(|n| actor_ix(&mut s, n)).unwrap_or(a);
                s.items.push(Item::Note {
                    left: a.min(b),
                    right: a.max(b),
                    side,
                    text: label_text(text),
                });
            }
            _ if word.starts_with("accTitle") || word.starts_with("accDescr") => {}
            "activate" | "deactivate" | "destroy" | "link" | "links" | "properties" | "details" => {
            }
            _ => message(&mut s, l),
        }
    }
    for b in open.into_iter().rev() {
        if !b {
            s.items.push(Item::Close);
        }
    }
    s
}

/// `A->>+B: text` and the other arrows.
fn message(s: &mut Seq, l: &str) {
    let (head, text) = l.split_once(':').unwrap_or((l, ""));
    let Some(k) = head.find('-') else {
        return;
    };
    let from = head[..k].trim();
    const ARROWS: [(&str, bool, Tip); 8] = [
        ("-->>", true, Tip::Arrow),
        ("->>", false, Tip::Arrow),
        ("--x", true, Tip::Cross),
        ("-x", false, Tip::Cross),
        ("--)", true, Tip::Async),
        ("-)", false, Tip::Async),
        ("-->", true, Tip::Open),
        ("->", false, Tip::Open),
    ];
    let part = &head[k..];
    let Some((arrow, dotted, tip)) = ARROWS.iter().find(|(a, ..)| part.starts_with(a)) else {
        return;
    };
    let to = part[arrow.len()..]
        .trim()
        .trim_start_matches(['+', '-'])
        .trim();
    if from.is_empty() || to.is_empty() {
        return;
    }
    let from = actor_ix(s, from);
    let to = actor_ix(s, to);
    s.items.push(Item::Msg {
        from,
        to,
        text: label_text(text),
        dotted: *dotted,
        tip: *tip,
    });
}

/// Where a sequence diagram's rows go.
#[derive(Clone, Debug, PartialEq)]
pub enum SeqRow {
    /// A message's line (`y`) and its text's top.
    Msg {
        y: f32,
        text_y: f32,
    },
    /// A message to itself: a loop `w` wide from `y` down.
    SelfMsg {
        y: f32,
        text_y: f32,
        w: f32,
    },
    Note(Rect),
    None,
}

/// A `loop` / `alt` … box and its `else` lines.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockGeo {
    pub rect: Rect,
    pub item: usize,
    pub elses: Vec<(f32, usize)>,
}

#[derive(Clone, Debug, Default)]
pub struct SeqLayout {
    /// The lifelines' x.
    pub x: Vec<f32>,
    /// An actor's box (or figure with its name).
    pub boxes: Vec<Vec2>,
    /// The actors' row (at the top, and again at `bottom`).
    pub head_h: f32,
    pub rows: Vec<SeqRow>,
    pub blocks: Vec<BlockGeo>,
    pub bottom: f32,
    pub size: Vec2,
    /// Text sizes per item (messages, notes) and per actor.
    pub text: Vec<Vec2>,
    pub actor_text: Vec<Vec2>,
}

const FIGURE_H: f32 = 36.0;
const NOTE_WRAP: f32 = 220.0;

pub fn layout_seq(s: &Seq, m: Measure) -> SeqLayout {
    let n = s.actors.len();
    let actor_text: Vec<Vec2> = s
        .actors
        .iter()
        .map(|a| m(&a.label, NODE_FONT, 160.0))
        .collect();
    let boxes: Vec<Vec2> = s
        .actors
        .iter()
        .zip(&actor_text)
        .map(|(a, t)| {
            if a.person {
                vec2((t.x + 8.0).max(44.0), FIGURE_H + t.y)
            } else {
                vec2((t.x + 26.0).max(72.0), t.y + 18.0)
            }
        })
        .collect();
    let head_h = boxes.iter().map(|b| b.y).fold(0.0, f32::max);
    let text: Vec<Vec2> = s
        .items
        .iter()
        .map(|it| match it {
            Item::Msg { text, .. } => m(text, MSG_FONT, MSG_WRAP),
            Item::Note { text, .. } => m(text, NOTE_FONT, NOTE_WRAP),
            Item::Open { kind, label } => {
                m(kind, TITLE_FONT, f32::INFINITY)
                    + vec2(
                        m(&format!("[{label}]"), TITLE_FONT, f32::INFINITY).x + 30.0,
                        0.0,
                    )
            }
            Item::Else { label } => m(&format!("[{label}]"), TITLE_FONT, f32::INFINITY),
            Item::Close => Vec2::ZERO,
        })
        .collect();
    let num_w = if s.numbered { 20.0 } else { 0.0 };

    // across: gaps between lifelines, wide enough for what's between them
    let mut gap: Vec<f32> = (0..n.saturating_sub(1))
        .map(|i| boxes[i].x / 2.0 + boxes[i + 1].x / 2.0 + 28.0)
        .collect();
    let mut left_room = boxes.first().map_or(40.0, |b| b.x / 2.0 + 8.0);
    let mut right_room = boxes.last().map_or(40.0, |b| b.x / 2.0 + 8.0);
    let mut spans: Vec<(usize, usize, f32)> = Vec::new();
    let need_right = |i: usize, w: f32, spans: &mut Vec<(usize, usize, f32)>, rr: &mut f32| {
        if i + 1 < n {
            spans.push((i, i + 1, w));
        } else {
            *rr = rr.max(w);
        }
    };
    for (k, it) in s.items.iter().enumerate() {
        let t = text[k];
        match it {
            Item::Msg { from, to, .. } if from != to => {
                spans.push(((*from).min(*to), (*from).max(*to), t.x + 36.0 + num_w));
            }
            Item::Msg { from, .. } => {
                let w = (t.x + 16.0).max(44.0) + num_w;
                need_right(*from, w + 12.0, &mut spans, &mut right_room);
            }
            Item::Note {
                left, right, side, ..
            } => {
                let w = t.x + 20.0;
                match side {
                    NoteSide::Over if left == right => {
                        if *left > 0 {
                            spans.push((left - 1, *left, w / 2.0 + boxes[left - 1].x / 2.0 + 8.0));
                        } else {
                            left_room = left_room.max(w / 2.0 + 6.0);
                        }
                        let rb = boxes.get(left + 1).map_or(0.0, |b| b.x / 2.0);
                        need_right(*left, w / 2.0 + rb + 8.0, &mut spans, &mut right_room);
                    }
                    NoteSide::Over => spans.push((*left, *right, w - 40.0)),
                    NoteSide::Left => {
                        if *left > 0 {
                            spans.push((left - 1, *left, w + 26.0));
                        } else {
                            left_room = left_room.max(w + 18.0);
                        }
                    }
                    NoteSide::Right => need_right(*left, w + 26.0, &mut spans, &mut right_room),
                }
            }
            _ => {}
        }
    }
    spans.sort_by_key(|(a, b, _)| b - a);
    for (lo, hi, need) in spans {
        if hi <= lo || hi > gap.len() {
            continue;
        }
        let have: f32 = gap[lo..hi].iter().sum();
        if have < need {
            let extra = (need - have) / (hi - lo) as f32;
            for g in &mut gap[lo..hi] {
                *g += extra;
            }
        }
    }
    let mut x = vec![left_room; n];
    for i in 1..n {
        x[i] = x[i - 1] + gap[i - 1];
    }
    let mut width = x.last().copied().unwrap_or(0.0) + right_room;

    // down: one row per item
    let mut y = head_h + 18.0;
    let mut rows = Vec::with_capacity(s.items.len());
    let mut blocks: Vec<BlockGeo> = Vec::new();
    // open blocks: (index in `blocks`, x range of what's in them)
    let mut stack: Vec<(usize, f32, f32)> = Vec::new();
    let extend = |stack: &mut Vec<(usize, f32, f32)>, a: f32, b: f32| {
        if let Some(top) = stack.last_mut() {
            top.1 = top.1.min(a);
            top.2 = top.2.max(b);
        }
    };
    for (k, it) in s.items.iter().enumerate() {
        let t = text[k];
        match it {
            Item::Msg { from, to, .. } if from != to => {
                let text_y = y;
                y += t.y + 3.0;
                rows.push(SeqRow::Msg { y, text_y });
                y += 16.0;
                extend(&mut stack, x[*from].min(x[*to]), x[*from].max(x[*to]));
            }
            Item::Msg { from, .. } => {
                let text_y = y;
                y += t.y + 3.0;
                let w = 34.0;
                rows.push(SeqRow::SelfMsg { y, text_y, w });
                y += 18.0 + 16.0;
                extend(&mut stack, x[*from], x[*from] + (t.x + 16.0).max(w) + num_w);
            }
            Item::Note {
                left, right, side, ..
            } => {
                let w = t.x + 20.0;
                let h = t.y + 12.0;
                let (a, b) = match side {
                    NoteSide::Over if left == right => (x[*left] - w / 2.0, x[*left] + w / 2.0),
                    NoteSide::Over => {
                        let (a, b) = (x[*left] - 20.0, x[*right] + 20.0);
                        let extra = ((w - (b - a)) / 2.0).max(0.0);
                        (a - extra, b + extra)
                    }
                    NoteSide::Left => (x[*left] - 12.0 - w, x[*left] - 12.0),
                    NoteSide::Right => (x[*left] + 12.0, x[*left] + 12.0 + w),
                };
                let r = Rect::from_min_max(pos2(a, y), pos2(b, y + h));
                rows.push(SeqRow::Note(r));
                extend(&mut stack, a, b);
                y += h + 12.0;
            }
            Item::Open { .. } => {
                rows.push(SeqRow::None);
                blocks.push(BlockGeo {
                    rect: Rect::from_min_size(pos2(0.0, y), Vec2::ZERO),
                    item: k,
                    elses: Vec::new(),
                });
                stack.push((blocks.len() - 1, f32::INFINITY, f32::NEG_INFINITY));
                y += t.y + 14.0;
            }
            Item::Else { .. } => {
                rows.push(SeqRow::None);
                y += 4.0;
                if let Some(&(b, ..)) = stack.last() {
                    blocks[b].elses.push((y, k));
                    extend(&mut stack, f32::INFINITY, x[0] + t.x + 30.0);
                }
                y += t.y + 12.0;
            }
            Item::Close => {
                rows.push(SeqRow::None);
                if let Some((b, mut a, mut z)) = stack.pop() {
                    y += 6.0;
                    if a > z {
                        a = x.first().copied().unwrap_or(0.0) - 20.0;
                        z = x.last().copied().unwrap_or(0.0) + 20.0;
                    }
                    let (a, mut z) = (a - 14.0, z + 14.0);
                    let head_w = text[blocks[b].item].x;
                    z = z.max(a + head_w);
                    blocks[b].rect = Rect::from_min_max(pos2(a, blocks[b].rect.top()), pos2(z, y));
                    y += 10.0;
                    let (a, z) = (a - 2.0, z + 2.0);
                    extend(&mut stack, a, z);
                }
            }
        }
    }
    let bottom = y + 6.0;
    // nothing out on the left
    let mut min_x = 0.0f32;
    for r in &rows {
        if let SeqRow::Note(r) = r {
            min_x = min_x.min(r.left());
            width = width.max(r.right() + 8.0);
        }
    }
    for b in &blocks {
        min_x = min_x.min(b.rect.left());
        width = width.max(b.rect.right() + 8.0);
    }
    let shift = if min_x < 4.0 { 4.0 - min_x } else { 0.0 };
    if shift > 0.0 {
        for v in &mut x {
            *v += shift;
        }
        for r in &mut rows {
            if let SeqRow::Note(r) = r {
                *r = r.translate(vec2(shift, 0.0));
            }
        }
        for b in &mut blocks {
            b.rect = b.rect.translate(vec2(shift, 0.0));
        }
        width += shift;
    }
    SeqLayout {
        x,
        boxes,
        head_h,
        rows,
        blocks,
        bottom,
        size: vec2(width, bottom + head_h + 4.0),
        text,
        actor_text,
    }
}

// ---------------------------------------------------------------------------
// Pie and xy charts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Pie {
    pub title: Option<String>,
    /// `showData`: the values in the legend.
    pub show_data: bool,
    pub slices: Vec<(String, f64)>,
}

pub fn parse_pie(lines: &[String]) -> Pie {
    let mut p = Pie::default();
    let head = |p: &mut Pie, rest: &str| {
        let mut rest = rest.trim();
        if let Some(r) = rest.strip_prefix("showData") {
            p.show_data = true;
            rest = r.trim();
        }
        if let Some(t) = rest.strip_prefix("title") {
            p.title = Some(label_text(t));
        }
    };
    head(&mut p, lines[0].strip_prefix("pie").unwrap_or(""));
    for l in &lines[1..] {
        if l.starts_with("title") || l.starts_with("showData") {
            head(&mut p, l);
        } else if let Some((k, v)) = l.rsplit_once(':') {
            if let Ok(v) = v.trim().trim_end_matches(';').parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    p.slices.push((label_text(k), v));
                }
            }
        }
    }
    p
}

/// Each slice's share and its angles (radians, clockwise from 12 o'clock).
pub fn pie_slices(values: &[f64]) -> Vec<(f32, f32, f32)> {
    let total: f64 = values.iter().filter(|v| **v > 0.0).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut a = 0.0f32;
    values
        .iter()
        .map(|v| {
            let share = (v.max(0.0) / total) as f32;
            let b = a + share * TAU;
            let s = (share, a, b);
            a = b;
            s
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// `line` (else `bar`).
    pub line: bool,
    pub name: String,
    /// NaN = not a number (not drawn).
    pub values: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct XyChart {
    pub title: Option<String>,
    pub x_title: Option<String>,
    pub x_labels: Vec<String>,
    pub y_title: Option<String>,
    pub y_range: Option<(f64, f64)>,
    pub series: Vec<Series>,
    /// `xychart-beta horizontal` (drawn upright anyway).
    pub horizontal: bool,
}

/// `[a, "b c", 3]` → its items.
fn list(s: &str) -> Vec<String> {
    let s = s.trim().trim_start_matches('[').trim_end_matches(']');
    let mut out = Vec::new();
    let (mut cur, mut quote) = (String::new(), false);
    for c in s.chars() {
        match c {
            '"' => quote = !quote,
            ',' if !quote => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() || !out.is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// An axis line after its keyword.
struct Axis {
    title: Option<String>,
    /// `[a, b, c]`
    labels: Option<Vec<String>>,
    /// `min --> max`
    range: Option<(f64, f64)>,
}

fn axis(rest: &str) -> Axis {
    let titled = |t: String| (!t.is_empty()).then_some(t);
    let rest = rest.trim();
    if let Some(open) = rest.find('[') {
        let title = label_text(&rest[..open]);
        return Axis {
            title: titled(title),
            labels: Some(list(&rest[open..])),
            range: None,
        };
    }
    if let Some((a, b)) = rest.split_once("-->") {
        let a = a.trim();
        let (title, lo) = match a.rfind(char::is_whitespace) {
            Some(i) => (label_text(&a[..i]), &a[i + 1..]),
            None => (String::new(), a),
        };
        let range = match (lo.trim().parse::<f64>(), b.trim().parse::<f64>()) {
            (Ok(lo), Ok(hi)) => Some((lo, hi)),
            _ => None,
        };
        return Axis {
            title: titled(title),
            labels: None,
            range,
        };
    }
    Axis {
        title: titled(label_text(rest)),
        labels: None,
        range: None,
    }
}

pub fn parse_xy(lines: &[String]) -> XyChart {
    let mut x = XyChart {
        horizontal: lines[0].contains("horizontal"),
        ..Default::default()
    };
    let mut x_range = None;
    for l in &lines[1..] {
        let (word, rest) = split_word(l);
        match word {
            "title" => x.title = Some(label_text(rest)),
            "x-axis" => {
                let Axis {
                    title: t,
                    labels,
                    range,
                } = axis(rest);
                x.x_title = t;
                if let Some(l) = labels {
                    x.x_labels = l;
                }
                x_range = range;
            }
            "y-axis" => {
                let Axis {
                    title: t, range, ..
                } = axis(rest);
                x.y_title = t;
                x.y_range = range;
            }
            "bar" | "line" => {
                let open = rest.find('[').unwrap_or(rest.len());
                x.series.push(Series {
                    line: word == "line",
                    name: label_text(&rest[..open]),
                    values: list(&rest[open..])
                        .iter()
                        .map(|v| v.parse::<f64>().unwrap_or(f64::NAN))
                        .collect(),
                });
            }
            _ => {}
        }
    }
    let n = x.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    if x.x_labels.is_empty() && n > 0 {
        x.x_labels = (0..n)
            .map(|i| match x_range {
                Some((a, b)) if n > 1 => short_num(a + (b - a) * i as f64 / (n - 1) as f64),
                _ => (i + 1).to_string(),
            })
            .collect();
    }
    x
}

/// Round tick steps over [lo, hi]: (low end, high end, step).
pub fn nice_ticks(lo: f64, hi: f64, target: usize) -> (f64, f64, f64) {
    let (lo, hi) = if hi > lo { (lo, hi) } else { (lo, lo + 1.0) };
    let raw = (hi - lo) / target.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let step = mag
        * if norm <= 1.0 {
            1.0
        } else if norm <= 2.0 {
            2.0
        } else if norm <= 2.5 {
            2.5
        } else if norm <= 5.0 {
            5.0
        } else {
            10.0
        };
    ((lo / step).floor() * step, (hi / step).ceil() * step, step)
}

/// The y axis: (low, high, tick step) — the chart's own range, else the data's (from 0 when
/// there are bars).
pub fn xy_range(xy: &XyChart) -> (f64, f64, f64) {
    if let Some((a, b)) = xy.y_range {
        if b > a {
            return (a, b, nice_ticks(a, b, 5).2);
        }
    }
    let vals: Vec<f64> = xy
        .series
        .iter()
        .flat_map(|s| s.values.iter().copied())
        .filter(|v| v.is_finite())
        .collect();
    if vals.is_empty() {
        return (0.0, 1.0, 0.2);
    }
    let (mut lo, mut hi) = vals
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(*v), b.max(*v))
        });
    if xy.series.iter().any(|s| !s.line) {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    nice_ticks(lo, hi, 5)
}

/// A number for an axis (as many decimals as the step needs; thousands grouped).
pub fn fmt_num(v: f64, step: f64) -> String {
    let dec = if step >= 1.0 || step <= 0.0 {
        0
    } else {
        (-step.log10()).ceil().clamp(0.0, 6.0) as usize
    };
    let s = format!("{v:.dec$}");
    if dec > 0 || v.abs() < 10000.0 {
        return s;
    }
    let (sign, digits) = s.strip_prefix('-').map_or(("", s.as_str()), |d| ("-", d));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// A value as written: whole numbers without decimals, others with at most two.
pub fn short_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        return fmt_num(v.round(), 1.0);
    }
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// What [`show`] did.
pub enum Shown {
    /// Drawn here (the frame's rect).
    Drawn(Rect),
    /// Not a type drawn here (its name; "" = empty) — show the code instead.
    Unsupported(String),
}

/// Parsed, measured and laid out once per source.
struct Prepared {
    diagram: Result<Diagram, String>,
    flow: Option<(FlowSizes, FlowLayout)>,
    seq: Option<SeqLayout>,
}

fn hash_of(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn prepare(ui: &egui::Ui, id: egui::Id, src: &str) -> Arc<Prepared> {
    if let Some(p) = ui.data(|d| d.get_temp::<Arc<Prepared>>(id)) {
        return p;
    }
    let diagram = parse(src);
    let painter = ui.painter();
    let measure = |t: &str, size: f32, wrap: f32| {
        painter
            .layout(
                t.to_string(),
                FontId::proportional(size),
                Color32::PLACEHOLDER,
                wrap,
            )
            .size()
    };
    let (mut flow, mut seq) = (None, None);
    match &diagram {
        Ok(Diagram::Flow(f)) => {
            let z = flow_sizes(f, &measure);
            let l = layout_flow(f, &z);
            flow = Some((z, l));
        }
        Ok(Diagram::Seq(s)) => seq = Some(layout_seq(s, &measure)),
        _ => {}
    }
    let prep = Arc::new(Prepared { diagram, flow, seq });
    ui.data_mut(|d| d.insert_temp(id, prep.clone()));
    prep
}

/// Draw a ```` ```mermaid ```` block: the diagram in a card with Copy and a Source toggle.
pub fn show(ui: &mut egui::Ui, src: &str) -> Shown {
    let id = egui::Id::unique(("mermaid", hash_of(src)));
    let prep = prepare(ui, id, src);
    let diagram = match &prep.diagram {
        Ok(d) => d,
        Err(kind) => return Shown::Unsupported(kind.clone()),
    };
    let p = pal(ui);
    let bg = p.crust;
    let src_id = id.with("source");
    let mut source = ui.data(|d| d.get_temp::<bool>(src_id)).unwrap_or(false);
    let kind = match diagram {
        Diagram::Flow(_) => "Flowchart",
        Diagram::Seq(_) => "Sequence diagram",
        Diagram::Pie(_) => "Pie chart",
        Diagram::Xy(_) => "Chart",
    };
    let r = egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin {
            left: 12,
            right: 12,
            top: 7,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(kind).size(11.0).color(p.faint));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (label, tip) = if source {
                        ("Diagram", "Show the drawing")
                    } else {
                        ("Source", "Show the Mermaid text")
                    };
                    if small_link(ui, label, p).on_hover_text(tip).clicked() {
                        source = !source;
                    }
                    if small_link(ui, "Copy", p)
                        .on_hover_text("Copy the Mermaid text")
                        .clicked()
                    {
                        ui.ctx().copy_text(src.trim_end().to_string());
                    }
                });
            });
            if source {
                egui::ScrollArea::horizontal()
                    .id_salt(id.with("src_scroll"))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(src.trim_end())
                                    .monospace()
                                    .size(12.5)
                                    .color(p.text),
                            )
                            .extend(),
                        );
                    });
                return;
            }
            match diagram {
                Diagram::Flow(f) => {
                    if let Some((z, l)) = &prep.flow {
                        canvas(ui, id, l.size, |ui, rect, s| {
                            paint_flow(ui, rect, s, f, z, l, p, bg)
                        });
                    }
                }
                Diagram::Seq(q) => {
                    if let Some(l) = &prep.seq {
                        canvas(ui, id, l.size, |ui, rect, s| {
                            paint_seq(ui, rect, s, q, l, p, bg)
                        });
                    }
                }
                Diagram::Pie(pie) => {
                    let size = pie_size(ui, pie);
                    canvas(ui, id, size, |ui, rect, s| {
                        paint_pie(ui, rect, s, pie, p, bg)
                    });
                }
                Diagram::Xy(xy) => {
                    let w = ui.available_width().clamp(320.0, 720.0);
                    let h = 290.0
                        + if xy.title.is_some() { 24.0 } else { 0.0 }
                        + if xy.series.len() > 1 { 20.0 } else { 0.0 };
                    canvas(ui, id, vec2(w, h), |ui, rect, s| {
                        paint_xy(ui, rect, s, xy, p, bg, id)
                    });
                }
            }
        })
        .response
        .rect;
    ui.data_mut(|d| d.insert_temp(src_id, source));
    Shown::Drawn(r)
}

fn small_link(ui: &mut egui::Ui, text: &str, p: &Palette) -> egui::Response {
    ui.add(
        egui::Label::new(RichText::new(text).size(11.5).color(p.accent_hover))
            .sense(Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A drawing of `natural` size: centred when it fits, at most `MIN_SCALE` smaller, else in a
/// sideways scroll.
fn canvas(
    ui: &mut egui::Ui,
    id: egui::Id,
    natural: Vec2,
    paint: impl FnOnce(&mut egui::Ui, Rect, f32),
) {
    let avail = ui.available_width().max(60.0);
    let scale = (avail / natural.x.max(1.0)).clamp(MIN_SCALE, 1.0);
    let size = natural * scale;
    if size.x <= avail + 0.5 {
        let pad = ((avail - size.x) / 2.0).floor();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(pad);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            paint(ui, rect, scale);
        });
    } else {
        egui::ScrollArea::horizontal()
            .id_salt(id.with("scroll"))
            .show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                paint(ui, rect, scale);
            });
    }
}

/// Text centred on `c` (several lines centred too), wrapping at `wrap`.
fn text_center(
    painter: &egui::Painter,
    c: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    wrap: f32,
    weight: Option<f32>,
) {
    let mut fmt = egui::TextFormat::simple(FontId::proportional(size), color);
    if let Some(w) = weight {
        fmt.coords.push("wght", w);
    }
    let mut job = LayoutJob::single_section(text.to_string(), fmt);
    job.wrap.max_width = wrap;
    job.halign = Align::Center;
    let g = painter.layout_job(job);
    let pos = c - g.rect.center().to_vec2();
    painter.galley(pos, g, color);
}

/// Text with its left top at `at`.
fn text_at(
    painter: &egui::Painter,
    at: Pos2,
    text: &str,
    size: f32,
    color: Color32,
    weight: Option<f32>,
) -> Rect {
    let mut fmt = egui::TextFormat::simple(FontId::proportional(size), color);
    if let Some(w) = weight {
        fmt.coords.push("wght", w);
    }
    let g = painter.layout_job(LayoutJob::single_section(text.to_string(), fmt));
    let r = Rect::from_min_size(at, g.size());
    painter.galley(at, g, color);
    r
}

fn arrow_tip(painter: &egui::Painter, tip: Pos2, dir: Vec2, s: f32, color: Color32) {
    let d = dir.normalized();
    let nrm = d.rot90();
    let base = tip - d * 9.0 * s;
    painter.add(Shape::convex_polygon(
        vec![tip, base + nrm * 4.5 * s, base - nrm * 4.5 * s],
        color,
        Stroke::NONE,
    ));
}

fn bezier(a: Pos2, c1: Pos2, c2: Pos2, b: Pos2) -> Vec<Pos2> {
    CubicBezierShape::from_points_stroke([a, c1, c2, b], false, Color32::TRANSPARENT, Stroke::NONE)
        .flatten(Some(0.4))
}

/// A smooth curve through `pts`, leaving and entering each point along the rank axis.
fn smooth(pts: &[Pos2], vertical: bool) -> Vec<Pos2> {
    let mut out = vec![pts[0]];
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (c1, c2) = if vertical {
            let d = (b.y - a.y) / 2.0;
            (pos2(a.x, a.y + d), pos2(b.x, b.y - d))
        } else {
            let d = (b.x - a.x) / 2.0;
            (pos2(a.x + d, a.y), pos2(b.x - d, b.y))
        };
        if (a.x - b.x).abs() < 0.5 || (a.y - b.y).abs() < 0.5 {
            out.push(b);
        } else {
            out.extend(bezier(a, c1, c2, b).into_iter().skip(1));
        }
    }
    out
}

/// The direction a polyline ends in (a few points back, for curves).
fn end_dir(pts: &[Pos2]) -> Vec2 {
    let last = pts[pts.len() - 1];
    for q in pts.iter().rev().skip(1) {
        let d = last - *q;
        if d.length() > 3.0 {
            return d.normalized();
        }
    }
    vec2(0.0, 1.0)
}

/// Shorten a polyline's end by `t` (room for its head).
fn trim_end(pts: &mut [Pos2], t: f32) {
    let n = pts.len();
    if n >= 2 {
        let d = pts[n - 1] - pts[n - 2];
        if d.length() > t {
            pts[n - 1] -= d.normalized() * t;
        }
    }
}

fn paint_head(
    painter: &egui::Painter,
    head: Head,
    tip: Pos2,
    dir: Vec2,
    s: f32,
    c: Color32,
    bg: Color32,
) {
    match head {
        Head::None => {}
        Head::Arrow => arrow_tip(painter, tip, dir, s, c),
        Head::Circle => {
            painter.circle(tip - dir * 4.0 * s, 4.0 * s, bg, Stroke::new(1.4 * s, c));
        }
        Head::Cross => {
            let m = tip - dir * 5.0 * s;
            let (a, b) = (dir.rot90() + dir, dir.rot90() - dir);
            let st = Stroke::new(1.6 * s, c);
            painter.line_segment([m - a * 3.5 * s, m + a * 3.5 * s], st);
            painter.line_segment([m - b * 3.5 * s, m + b * 3.5 * s], st);
        }
    }
}

/// A flowchart's node colours: (fill, outline).
fn node_colors(p: &Palette, bg: Color32) -> (Color32, Color32) {
    (
        mix(bg, p.accent, if p.dark { 0.22 } else { 0.09 }),
        mix(bg, p.accent, if p.dark { 0.7 } else { 0.6 }),
    )
}

fn ellipse_points(c: Pos2, r: Vec2, from: f32, to: f32) -> Vec<Pos2> {
    let n = 24;
    (0..=n)
        .map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            c + vec2(a.cos() * r.x, a.sin() * r.y)
        })
        .collect()
}

fn paint_node(
    painter: &egui::Painter,
    r: Rect,
    shape: NodeShape,
    s: f32,
    fill: Color32,
    line: Color32,
) {
    let st = Stroke::new(1.3 * s.max(0.8), line);
    let (l, t, rt, b, c) = (r.left(), r.top(), r.right(), r.bottom(), r.center());
    let poly = |pts: Vec<Pos2>| {
        painter.add(Shape::convex_polygon(pts, fill, st));
    };
    match shape {
        NodeShape::Rect => {
            painter.rect(r, 4.0 * s, fill, st, egui::StrokeKind::Inside);
        }
        NodeShape::Round => {
            painter.rect(r, 12.0 * s, fill, st, egui::StrokeKind::Inside);
        }
        NodeShape::Stadium => {
            painter.rect(r, r.height() / 2.0, fill, st, egui::StrokeKind::Inside);
        }
        NodeShape::Subroutine => {
            painter.rect(r, 2.0 * s, fill, st, egui::StrokeKind::Inside);
            for x in [l + 7.0 * s, rt - 7.0 * s] {
                painter.line_segment([pos2(x, t), pos2(x, b)], st);
            }
        }
        NodeShape::Cylinder => {
            let ry = 6.0 * s;
            let rx = r.width() / 2.0;
            let body = Rect::from_min_max(pos2(l, t + ry), pos2(rt, b - ry));
            painter.rect_filled(body, 0.0, fill);
            painter.add(Shape::ellipse_filled(pos2(c.x, b - ry), vec2(rx, ry), fill));
            painter.line_segment([pos2(l, t + ry), pos2(l, b - ry)], st);
            painter.line_segment([pos2(rt, t + ry), pos2(rt, b - ry)], st);
            painter.add(Shape::line(
                ellipse_points(pos2(c.x, b - ry), vec2(rx, ry), 0.0, PI),
                st,
            ));
            painter.add(Shape::ellipse_filled(pos2(c.x, t + ry), vec2(rx, ry), fill));
            painter.add(Shape::ellipse_stroke(pos2(c.x, t + ry), vec2(rx, ry), st));
        }
        NodeShape::Circle => {
            painter.circle(c, r.width() / 2.0, fill, st);
        }
        NodeShape::DoubleCircle => {
            painter.circle(c, r.width() / 2.0, fill, st);
            painter.circle_stroke(c, r.width() / 2.0 - 4.0 * s, st);
        }
        NodeShape::Diamond => poly(vec![
            pos2(c.x, t),
            pos2(rt, c.y),
            pos2(c.x, b),
            pos2(l, c.y),
        ]),
        NodeShape::Hexagon => {
            let k = r.height() * 0.3;
            poly(vec![
                pos2(l + k, t),
                pos2(rt - k, t),
                pos2(rt, c.y),
                pos2(rt - k, b),
                pos2(l + k, b),
                pos2(l, c.y),
            ])
        }
        NodeShape::Lean => {
            let k = r.height() * 0.3;
            poly(vec![
                pos2(l + k, t),
                pos2(rt, t),
                pos2(rt - k, b),
                pos2(l, b),
            ])
        }
        NodeShape::Trapezoid => {
            let k = r.height() * 0.3;
            poly(vec![
                pos2(l + k, t),
                pos2(rt - k, t),
                pos2(rt, b),
                pos2(l, b),
            ])
        }
        NodeShape::Flag => {
            let k = 12.0 * s;
            let notch = pos2(l + k, c.y);
            painter.add(Shape::convex_polygon(
                vec![pos2(l, t), pos2(rt, t), pos2(rt, c.y), notch],
                fill,
                Stroke::NONE,
            ));
            painter.add(Shape::convex_polygon(
                vec![notch, pos2(rt, c.y), pos2(rt, b), pos2(l, b)],
                fill,
                Stroke::NONE,
            ));
            painter.add(Shape::closed_line(
                vec![pos2(l, t), pos2(rt, t), pos2(rt, b), pos2(l, b), notch],
                st,
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_flow(
    ui: &mut egui::Ui,
    rect: Rect,
    s: f32,
    f: &Flow,
    z: &FlowSizes,
    l: &FlowLayout,
    p: &Palette,
    bg: Color32,
) {
    let painter = ui.painter_at(rect.expand(2.0));
    let at = |q: Pos2| rect.min + q.to_vec2() * s;
    let r_at = |r: Rect| Rect::from_min_max(at(r.min), at(r.max));
    // subgraphs, outer ones first
    let group_fill = mix(bg, p.subtext, if p.dark { 0.10 } else { 0.05 });
    let group_line = mix(bg, p.subtext, 0.35);
    for r in l.groups.iter().flatten() {
        painter.rect(
            r_at(*r),
            8.0 * s,
            group_fill,
            Stroke::new(1.0, group_line),
            egui::StrokeKind::Inside,
        );
    }
    // their titles go over the edges that cross them (painted after the edges)
    let mut title_shapes = Vec::new();
    for (g, gr) in f.groups.iter().zip(&l.groups) {
        let Some(r) = gr else {
            continue;
        };
        let r = r_at(*r);
        let g = painter.layout_job(theme::weighted_job(
            &g.title,
            TITLE_FONT * s,
            theme::SEMIBOLD,
            p.subtext,
        ));
        let at = r.min + vec2(10.0, 5.0) * s;
        let back = Rect::from_min_size(at, g.size()).expand2(vec2(4.0, 1.0) * s);
        title_shapes.push(Shape::rect_filled(back, 3.0 * s, group_fill));
        title_shapes.push(Shape::galley(at, g, p.subtext));
    }
    // edges
    let edge_c = mix(bg, p.text, 0.6);
    for (e, route) in f.edges.iter().zip(&l.edges) {
        if e.line == LineKind::Hidden || route.points.len() < 2 {
            continue;
        }
        let pts: Vec<Pos2> = route.points.iter().map(|q| at(*q)).collect();
        let curve = if route.self_loop {
            let (a, b) = (pts[0], pts[1]);
            bezier(a, a + vec2(34.0, -20.0) * s, b + vec2(34.0, 20.0) * s, b)
        } else {
            smooth(&pts, route.vertical)
        };
        let (width, c) = match e.line {
            LineKind::Thick => (2.6, p.text),
            _ => (1.3, edge_c),
        };
        let st = Stroke::new(width * s.max(0.8), c);
        let mut line = curve.clone();
        if e.head != Head::None {
            trim_end(&mut line, 5.0 * s);
        }
        if e.tail != Head::None {
            line.reverse();
            trim_end(&mut line, 5.0 * s);
            line.reverse();
        }
        if e.line == LineKind::Dotted {
            painter.extend(Shape::dashed_line(&line, st, 4.0 * s, 3.5 * s));
        } else {
            painter.add(Shape::line(line, st));
        }
        paint_head(
            &painter,
            e.head,
            curve[curve.len() - 1],
            end_dir(&curve),
            s,
            c,
            bg,
        );
        if e.tail != Head::None {
            let mut rev = curve.clone();
            rev.reverse();
            paint_head(
                &painter,
                e.tail,
                rev[rev.len() - 1],
                end_dir(&rev),
                s,
                c,
                bg,
            );
        }
    }
    painter.extend(title_shapes);
    // nodes
    let (fill, line) = node_colors(p, bg);
    for (i, n) in f.nodes.iter().enumerate() {
        let r = r_at(l.nodes[i]);
        paint_node(&painter, r, n.shape, s, fill, line);
        let c = match n.shape {
            NodeShape::Cylinder => r.center() + vec2(0.0, 3.0 * s),
            NodeShape::Flag => r.center() + vec2(5.0 * s, 0.0),
            _ => r.center(),
        };
        text_center(
            &painter,
            c,
            &n.label,
            NODE_FONT * s,
            p.text_strong,
            z.text[i].x * s + 4.0,
            None,
        );
    }
    // edge labels on top
    for (k, (e, route)) in f.edges.iter().zip(&l.edges).enumerate() {
        let Some(r) = route.label else {
            continue;
        };
        if e.label.is_empty() {
            continue;
        }
        let r = r_at(r);
        painter.rect_filled(r, 4.0 * s, bg);
        text_center(
            &painter,
            r.center(),
            &e.label,
            EDGE_FONT * s,
            p.subtext,
            (z.labels[k].x - 10.0) * s + 4.0,
            None,
        );
    }
}

fn paint_seq(
    ui: &mut egui::Ui,
    rect: Rect,
    s: f32,
    q: &Seq,
    l: &SeqLayout,
    p: &Palette,
    bg: Color32,
) {
    let painter = ui.painter_at(rect.expand(2.0));
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * s;
    let (fill, outline) = node_colors(p, bg);
    let line_c = mix(bg, p.text, 0.7);
    // blocks behind everything
    for b in &l.blocks {
        let r = Rect::from_min_max(
            at(b.rect.left(), b.rect.top()),
            at(b.rect.right(), b.rect.bottom()),
        );
        painter.rect(
            r,
            4.0 * s,
            theme::alpha(p.text, 0.025),
            Stroke::new(1.0, p.border_strong),
            egui::StrokeKind::Inside,
        );
        if let Some(Item::Open { kind, label }) = q.items.get(b.item) {
            let g = painter.layout_job(theme::weighted_job(
                kind,
                TITLE_FONT * s,
                theme::SEMIBOLD,
                p.text_strong,
            ));
            let tab = Rect::from_min_size(r.min, g.size() + vec2(14.0, 6.0) * s);
            painter.rect_filled(
                tab,
                egui::CornerRadius {
                    nw: 4,
                    ne: 0,
                    sw: 0,
                    se: 6,
                },
                mix(bg, p.text, 0.10),
            );
            painter.galley(tab.min + vec2(7.0, 3.0) * s, g, p.text_strong);
            if !label.is_empty() {
                text_at(
                    &painter,
                    pos2(tab.right() + 8.0 * s, tab.top() + 3.0 * s),
                    &format!("[{label}]"),
                    TITLE_FONT * s,
                    p.subtext,
                    None,
                );
            }
        }
        for (y, k) in &b.elses {
            let yy = at(0.0, *y).y;
            painter.extend(Shape::dashed_line(
                &[pos2(r.left(), yy), pos2(r.right(), yy)],
                Stroke::new(1.0, p.border_strong),
                4.0 * s,
                3.0 * s,
            ));
            if let Some(Item::Else { label }) = q.items.get(*k) {
                if !label.is_empty() {
                    text_at(
                        &painter,
                        pos2(r.left() + 8.0 * s, yy + 3.0 * s),
                        &format!("[{label}]"),
                        TITLE_FONT * s,
                        p.subtext,
                        None,
                    );
                }
            }
        }
    }
    // lifelines
    for &x in &l.x {
        painter.extend(Shape::dashed_line(
            &[at(x, l.head_h), at(x, l.bottom)],
            Stroke::new(1.0, p.border_strong),
            5.0 * s,
            4.0 * s,
        ));
    }
    // actors, at the top and again at the bottom
    for (i, a) in q.actors.iter().enumerate() {
        for y0 in [0.0, l.bottom] {
            let bx = l.boxes[i];
            let x = l.x[i];
            if a.person {
                let st = Stroke::new(1.5 * s, outline);
                let top = y0 + l.head_h - bx.y;
                let head = at(x, top + 7.0);
                painter.circle(head, 6.0 * s, fill, st);
                painter.line_segment([at(x, top + 13.0), at(x, top + 24.0)], st);
                painter.line_segment([at(x - 9.0, top + 17.0), at(x + 9.0, top + 17.0)], st);
                painter.line_segment([at(x, top + 24.0), at(x - 8.0, top + 33.0)], st);
                painter.line_segment([at(x, top + 24.0), at(x + 8.0, top + 33.0)], st);
                text_center(
                    &painter,
                    at(x, top + FIGURE_H + l.actor_text[i].y / 2.0),
                    &a.label,
                    NODE_FONT * s,
                    p.text_strong,
                    l.actor_text[i].x * s + 4.0,
                    None,
                );
            } else {
                let top = y0 + l.head_h - bx.y;
                let r = Rect::from_min_max(at(x - bx.x / 2.0, top), at(x + bx.x / 2.0, top + bx.y));
                painter.rect(
                    r,
                    5.0 * s,
                    fill,
                    Stroke::new(1.3 * s.max(0.8), outline),
                    egui::StrokeKind::Inside,
                );
                text_center(
                    &painter,
                    r.center(),
                    &a.label,
                    NODE_FONT * s,
                    p.text_strong,
                    l.actor_text[i].x * s + 4.0,
                    None,
                );
            }
        }
    }
    // messages and notes
    let mut num = 0;
    for (k, (it, row)) in q.items.iter().zip(&l.rows).enumerate() {
        match (it, row) {
            (
                Item::Msg {
                    from,
                    to,
                    text,
                    dotted,
                    tip,
                },
                _,
            ) => {
                num += 1;
                let st = Stroke::new(1.3 * s.max(0.8), line_c);
                let (start, dir, end, poly) = match row {
                    SeqRow::Msg { y, text_y } => {
                        let (x1, x2) = (l.x[*from], l.x[*to]);
                        let dir = if x2 >= x1 {
                            vec2(1.0, 0.0)
                        } else {
                            vec2(-1.0, 0.0)
                        };
                        let (a, b) = (at(x1, *y), at(x2, *y));
                        if !text.is_empty() {
                            text_center(
                                &painter,
                                at((x1 + x2) / 2.0, *text_y + l.text[k].y / 2.0),
                                text,
                                MSG_FONT * s,
                                p.text,
                                l.text[k].x * s + 4.0,
                                None,
                            );
                        }
                        (a, dir, b, vec![a, b])
                    }
                    SeqRow::SelfMsg { y, text_y, w } => {
                        let x = l.x[*from];
                        if !text.is_empty() {
                            let lead = if q.numbered { 22.0 } else { 6.0 };
                            text_at(
                                &painter,
                                at(x + lead, *text_y),
                                text,
                                MSG_FONT * s,
                                p.text,
                                None,
                            );
                        }
                        let pts = vec![
                            at(x, *y),
                            at(x + w, *y),
                            at(x + w, *y + 18.0),
                            at(x, *y + 18.0),
                        ];
                        (pts[0], vec2(-1.0, 0.0), pts[3], pts)
                    }
                    _ => continue,
                };
                let mut line = poly;
                if *tip != Tip::Open {
                    trim_end(&mut line, 4.0 * s);
                }
                if *dotted {
                    painter.extend(Shape::dashed_line(&line, st, 5.0 * s, 3.5 * s));
                } else {
                    painter.add(Shape::line(line, st));
                }
                match tip {
                    Tip::Arrow => arrow_tip(&painter, end, dir, s, line_c),
                    Tip::Open => {}
                    Tip::Cross => paint_head(&painter, Head::Cross, end, dir, s, line_c, bg),
                    Tip::Async => {
                        let base = end - dir * 9.0 * s;
                        let nrm = dir.rot90() * 4.5 * s;
                        painter.line_segment([base + nrm, end], st);
                    }
                }
                if q.numbered {
                    let c = start;
                    painter.circle_filled(c, 8.0 * s, p.accent);
                    text_center(
                        &painter,
                        c,
                        &num.to_string(),
                        10.0 * s,
                        p.on_accent,
                        f32::INFINITY,
                        Some(theme::SEMIBOLD),
                    );
                }
            }
            (Item::Note { text, .. }, SeqRow::Note(r)) => {
                let r = Rect::from_min_max(at(r.left(), r.top()), at(r.right(), r.bottom()));
                painter.rect(
                    r,
                    3.0 * s,
                    mix(bg, p.yellow, if p.dark { 0.18 } else { 0.14 }),
                    Stroke::new(1.0, mix(bg, p.yellow, 0.55)),
                    egui::StrokeKind::Inside,
                );
                text_center(
                    &painter,
                    r.center(),
                    text,
                    NOTE_FONT * s,
                    p.text,
                    l.text[k].x * s + 4.0,
                    None,
                );
            }
            _ => {}
        }
    }
}

/// Colours for chart series / pie slices.
fn series_color(p: &Palette, i: usize) -> Color32 {
    [
        p.accent, p.blue, p.orange, p.purple, p.pink, p.yellow, p.teal, p.red,
    ][i % 8]
}

/// Text that reads on `c`.
fn on_color(c: Color32) -> Color32 {
    let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if l > 160.0 {
        Color32::from_rgb(24, 28, 26)
    } else {
        Color32::WHITE
    }
}

const PIE_R: f32 = 92.0;

fn pie_legend(pie: &Pie, i: usize, share: f32) -> String {
    let (label, v) = &pie.slices[i];
    if pie.show_data {
        format!("{label}  {}  ·  {:.1}%", short_num(*v), share * 100.0)
    } else {
        format!("{label}  ·  {:.1}%", share * 100.0)
    }
}

fn pie_size(ui: &egui::Ui, pie: &Pie) -> Vec2 {
    let values: Vec<f64> = pie.slices.iter().map(|s| s.1).collect();
    let slices = pie_slices(&values);
    let mut lw = 0.0f32;
    for (i, (share, ..)) in slices.iter().enumerate() {
        let g = ui.painter().layout_no_wrap(
            pie_legend(pie, i, *share),
            FontId::proportional(12.5),
            Color32::PLACEHOLDER,
        );
        lw = lw.max(g.size().x);
    }
    let legend_h = slices.len() as f32 * 20.0;
    let title_h = if pie.title.is_some() { 26.0 } else { 0.0 };
    vec2(
        2.0 * PIE_R + 30.0 + 18.0 + lw + 8.0,
        title_h + (2.0 * PIE_R).max(legend_h) + 8.0,
    )
}

fn paint_pie(ui: &mut egui::Ui, rect: Rect, s: f32, pie: &Pie, p: &Palette, bg: Color32) {
    let painter = ui.painter_at(rect.expand(2.0));
    let mut top = rect.top();
    if let Some(t) = &pie.title {
        text_center(
            &painter,
            pos2(rect.center().x, top + 9.0 * s),
            t,
            14.0 * s,
            p.text_strong,
            rect.width(),
            Some(theme::SEMIBOLD),
        );
        top += 26.0 * s;
    }
    let values: Vec<f64> = pie.slices.iter().map(|s| s.1).collect();
    let slices = pie_slices(&values);
    let r = PIE_R * s;
    let legend_h = slices.len() as f32 * 20.0 * s;
    let c = pos2(rect.left() + r + 4.0 * s, top + r.max(legend_h / 2.0));
    let dir = |a: f32| vec2(a.sin(), -a.cos());
    for (i, &(_, a0, a1)) in slices.iter().enumerate() {
        let col = series_color(p, i);
        let pieces = ((a1 - a0) / (PI / 2.0)).ceil().max(1.0) as usize;
        for k in 0..pieces {
            let b0 = a0 + (a1 - a0) * k as f32 / pieces as f32;
            let b1 = a0 + (a1 - a0) * (k + 1) as f32 / pieces as f32;
            let seg = ((b1 - b0) / 0.04).ceil().max(2.0) as usize;
            let mut pts = vec![c];
            for j in 0..=seg {
                pts.push(c + dir(b0 + (b1 - b0) * j as f32 / seg as f32) * r);
            }
            // a stroke of its own colour: no anti-aliasing seam between the pieces
            painter.add(Shape::convex_polygon(pts, col, Stroke::new(1.0, col)));
        }
    }
    if slices.len() > 1 {
        for &(share, a0, _) in &slices {
            if share > 0.0 {
                painter.line_segment([c, c + dir(a0) * r], Stroke::new(1.5 * s, bg));
            }
        }
    }
    for (i, &(share, a0, a1)) in slices.iter().enumerate() {
        if share >= 0.05 {
            let at = c + dir((a0 + a1) / 2.0) * r * 0.64;
            text_center(
                &painter,
                at,
                &format!("{:.0}%", share * 100.0),
                12.0 * s,
                on_color(series_color(p, i)),
                f32::INFINITY,
                Some(theme::SEMIBOLD),
            );
        }
    }
    // legend
    let lx = c.x + r + 30.0 * s;
    let mut ly = c.y - legend_h / 2.0;
    for (i, &(share, ..)) in slices.iter().enumerate() {
        let sq = Rect::from_min_size(pos2(lx, ly + 4.0 * s), vec2(11.0, 11.0) * s);
        painter.rect_filled(sq, 2.5 * s, series_color(p, i));
        text_at(
            &painter,
            pos2(lx + 18.0 * s, ly + 1.5 * s),
            &pie_legend(pie, i, share),
            12.5 * s,
            p.text,
            None,
        );
        ly += 20.0 * s;
    }
}

fn series_name(xy: &XyChart, i: usize) -> String {
    let sr = &xy.series[i];
    if !sr.name.is_empty() {
        return sr.name.clone();
    }
    let same: Vec<usize> = (0..xy.series.len())
        .filter(|k| xy.series[*k].line == sr.line)
        .collect();
    let kind = if sr.line { "Line" } else { "Bar" };
    if same.len() > 1 {
        format!(
            "{kind} {}",
            same.iter().position(|k| *k == i).unwrap_or(0) + 1
        )
    } else {
        kind.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_xy(
    ui: &mut egui::Ui,
    rect: Rect,
    s: f32,
    xy: &XyChart,
    p: &Palette,
    bg: Color32,
    id: egui::Id,
) {
    let painter = ui.painter_at(rect.expand(2.0));
    let mut top = rect.top();
    if let Some(t) = &xy.title {
        text_center(
            &painter,
            pos2(rect.center().x, top + 9.0 * s),
            t,
            14.0 * s,
            p.text_strong,
            rect.width(),
            Some(theme::SEMIBOLD),
        );
        top += 24.0 * s;
    }
    if xy.series.len() > 1 {
        // legend: swatches and names, centred
        let items: Vec<(Color32, String, bool)> = (0..xy.series.len())
            .map(|i| (series_color(p, i), series_name(xy, i), xy.series[i].line))
            .collect();
        let widths: Vec<f32> = items
            .iter()
            .map(|(_, n, _)| {
                painter
                    .layout_no_wrap(n.clone(), FontId::proportional(12.0 * s), p.text)
                    .size()
                    .x
                    + 34.0 * s
            })
            .collect();
        let mut x = rect.center().x - widths.iter().sum::<f32>() / 2.0;
        for ((col, name, line), w) in items.iter().zip(&widths) {
            let cy = top + 8.0 * s;
            if *line {
                painter.line_segment(
                    [pos2(x, cy), pos2(x + 14.0 * s, cy)],
                    Stroke::new(2.2 * s, *col),
                );
            } else {
                painter.rect_filled(
                    Rect::from_center_size(pos2(x + 6.0 * s, cy), vec2(11.0, 11.0) * s),
                    2.0 * s,
                    *col,
                );
            }
            text_at(
                &painter,
                pos2(x + 19.0 * s, cy - 7.5 * s),
                name,
                12.0 * s,
                p.text,
                None,
            );
            x += w;
        }
        top += 20.0 * s;
    }
    let (lo, hi, step) = xy_range(xy);
    let mut ticks = Vec::new();
    let mut v = (lo / step).ceil() * step;
    while v <= hi + step * 1e-6 && ticks.len() < 50 {
        ticks.push(v);
        v += step;
    }
    let font = 11.5 * s;
    let labels: Vec<String> = ticks.iter().map(|v| fmt_num(*v, step)).collect();
    let lw = labels
        .iter()
        .map(|t| {
            painter
                .layout_no_wrap(t.clone(), FontId::proportional(font), p.subtext)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let ytitle_w = if xy.y_title.is_some() { 20.0 * s } else { 0.0 };
    let left = rect.left() + ytitle_w + lw + 10.0 * s;
    let right = rect.right() - 10.0 * s;
    let bottom = rect.bottom() - 22.0 * s - if xy.x_title.is_some() { 20.0 * s } else { 0.0 };
    let plot = Rect::from_min_max(pos2(left, top + 8.0 * s), pos2(right, bottom));
    let to_y = |v: f64| {
        let t = ((v - lo) / (hi - lo)) as f32;
        plot.bottom() - t.clamp(-0.02, 1.02) * plot.height()
    };
    for (v, t) in ticks.iter().zip(&labels) {
        let y = to_y(*v);
        painter.hline(plot.x_range(), y, Stroke::new(1.0, p.border));
        let g = painter.layout_no_wrap(t.clone(), FontId::proportional(font), p.subtext);
        painter.galley(
            pos2(left - 6.0 * s - g.size().x, y - g.size().y / 2.0),
            g,
            p.subtext,
        );
    }
    painter.hline(
        plot.x_range(),
        plot.bottom(),
        Stroke::new(1.0, p.border_strong),
    );
    let n = xy
        .x_labels
        .len()
        .max(xy.series.iter().map(|s| s.values.len()).max().unwrap_or(0))
        .max(1);
    let slot = plot.width() / n as f32;
    // x labels (every k-th when crowded)
    let xw = xy
        .x_labels
        .iter()
        .map(|t| {
            painter
                .layout_no_wrap(t.clone(), FontId::proportional(font), p.subtext)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let every = ((xw + 8.0 * s) / slot).ceil().max(1.0) as usize;
    for (i, t) in xy.x_labels.iter().enumerate() {
        if i % every != 0 {
            continue;
        }
        let cx = plot.left() + slot * (i as f32 + 0.5);
        text_center(
            &painter,
            pos2(cx, plot.bottom() + 11.0 * s),
            t,
            font,
            p.subtext,
            f32::INFINITY,
            None,
        );
    }
    if let Some(t) = &xy.x_title {
        text_center(
            &painter,
            pos2(plot.center().x, rect.bottom() - 9.0 * s),
            t,
            12.0 * s,
            p.text,
            plot.width(),
            None,
        );
    }
    if let Some(t) = &xy.y_title {
        let g = painter.layout_no_wrap(t.clone(), FontId::proportional(12.0 * s), p.text);
        let pos = pos2(rect.left() + 2.0 * s, plot.center().y + g.size().x / 2.0);
        painter.add(TextShape::new(pos, g, p.text).with_angle(-PI / 2.0));
    }
    // hovered column, behind the marks
    let resp = ui.interact(plot, id.with("xy_hover"), Sense::hover());
    let hovered = resp
        .hover_pos()
        .map(|q| ((q.x - plot.left()) / slot).floor() as usize)
        .filter(|i| *i < n);
    if let Some(i) = hovered {
        let band = Rect::from_min_max(
            pos2(plot.left() + slot * i as f32, plot.top()),
            pos2(plot.left() + slot * (i + 1) as f32, plot.bottom()),
        );
        painter.rect_filled(band, 0.0, theme::alpha(p.text, 0.05));
    }
    // bars, side by side in each slot
    let bars: Vec<usize> = (0..xy.series.len())
        .filter(|i| !xy.series[*i].line)
        .collect();
    let base = to_y(0.0f64.clamp(lo, hi));
    if !bars.is_empty() {
        let group = slot * 0.72;
        let bw = group / bars.len() as f32;
        for (bi, &si) in bars.iter().enumerate() {
            let col = series_color(p, si);
            for (i, v) in xy.series[si].values.iter().enumerate() {
                if !v.is_finite() || i >= n {
                    continue;
                }
                let x0 = plot.left() + slot * i as f32 + (slot - group) / 2.0 + bw * bi as f32;
                let y = to_y(*v);
                let r = Rect::from_min_max(pos2(x0, y.min(base)), pos2(x0 + bw, y.max(base)))
                    .shrink2(vec2((bw * 0.08).min(3.0), 0.0));
                let radius = if *v >= 0.0 {
                    egui::CornerRadius {
                        nw: 3,
                        ne: 3,
                        sw: 0,
                        se: 0,
                    }
                } else {
                    egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 3,
                        se: 3,
                    }
                };
                painter.rect_filled(r, radius, col);
            }
        }
    }
    // lines with their points
    for (si, sr) in xy.series.iter().enumerate() {
        if !sr.line {
            continue;
        }
        let col = series_color(p, si);
        let pts: Vec<Pos2> = sr
            .values
            .iter()
            .enumerate()
            .filter(|(i, v)| v.is_finite() && *i < n)
            .map(|(i, v)| pos2(plot.left() + slot * (i as f32 + 0.5), to_y(*v)))
            .collect();
        painter.add(Shape::line(pts.clone(), Stroke::new(2.2 * s, col)));
        for q in pts {
            painter.circle(q, 3.2 * s, bg, Stroke::new(1.8 * s, col));
        }
    }
    if let Some(i) = hovered {
        resp.on_hover_ui_at_pointer(|ui| {
            if let Some(t) = xy.x_labels.get(i) {
                ui.label(RichText::new(t).strong());
            }
            for (si, sr) in xy.series.iter().enumerate() {
                if let Some(v) = sr.values.get(i).filter(|v| v.is_finite()) {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(r, 2.0, series_color(p, si));
                        ui.label(format!("{}: {}", series_name(xy, si), short_num(*v)));
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        clean(s).1
    }

    fn flow(s: &str) -> Flow {
        match parse(s) {
            Ok(Diagram::Flow(f)) => f,
            other => panic!("not a flowchart: {other:?}"),
        }
    }

    /// Text measured as 7 pt a character, 16 pt a line.
    fn fake(t: &str, _size: f32, _wrap: f32) -> Vec2 {
        let w = t.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        vec2(w as f32 * 7.0, t.lines().count().max(1) as f32 * 16.0)
    }

    fn id_of(f: &Flow, id: &str) -> usize {
        f.nodes.iter().position(|n| n.id == id).unwrap()
    }

    #[test]
    fn flowchart_shapes_and_labels() {
        let f = flow(
            "flowchart LR\n  A[Start] --> B(Round)\n  C([Stadium]) & D[[Sub]] --> E[(Database)]\n  F((Circle)) --- G{Decide?}\n  H>Flag] -.-> I{{Hex}}\n  J[/Lean/] ==> K[/Trap\\]\n  L[\"Quoted <br> label\"] --> M(((Double)))\n  N@{ shape: cyl, label: \"Store\" }\n%% a comment\n  classDef red fill:#f00\n  style A fill:#f9f\n  click A callback\n",
        );
        assert_eq!(f.dir, Dir::Right);
        let shape = |id: &str| f.nodes[id_of(&f, id)].shape;
        let label = |id: &str| f.nodes[id_of(&f, id)].label.clone();
        assert_eq!(shape("A"), NodeShape::Rect);
        assert_eq!(label("A"), "Start");
        assert_eq!(shape("B"), NodeShape::Round);
        assert_eq!(shape("C"), NodeShape::Stadium);
        assert_eq!(shape("D"), NodeShape::Subroutine);
        assert_eq!(shape("E"), NodeShape::Cylinder);
        assert_eq!(label("E"), "Database");
        assert_eq!(shape("F"), NodeShape::Circle);
        assert_eq!(shape("G"), NodeShape::Diamond);
        assert_eq!(label("G"), "Decide?");
        assert_eq!(shape("H"), NodeShape::Flag);
        assert_eq!(shape("I"), NodeShape::Hexagon);
        assert_eq!(shape("J"), NodeShape::Lean);
        assert_eq!(shape("K"), NodeShape::Trapezoid);
        assert_eq!(label("L"), "Quoted\nlabel");
        assert_eq!(shape("M"), NodeShape::DoubleCircle);
        assert_eq!(shape("N"), NodeShape::Cylinder);
        assert_eq!(label("N"), "Store");
        // classDef / style / click aren't nodes
        assert_eq!(f.nodes.len(), 14);
    }

    #[test]
    fn flowchart_edges() {
        let f = flow(
            "graph TD\nA-->B-->C\nA --- D\nB -.-> E\nC ==> F\nA -->|yes| G\nA -- no --> H\nD & E --> I & J\nX <--> Y\nP --o Q\nP --x R\nS ~~~ T\nU-. maybe .->V\nW -- \"quoted\" --- Z;Z-->A\n",
        );
        let e = |a: &str, b: &str| {
            f.edges
                .iter()
                .find(|e| e.from == id_of(&f, a) && e.to == id_of(&f, b))
                .unwrap_or_else(|| panic!("no edge {a} → {b}"))
                .clone()
        };
        assert_eq!(e("A", "B").head, Head::Arrow);
        assert_eq!(e("B", "C").line, LineKind::Solid);
        assert_eq!(e("A", "D").head, Head::None);
        assert_eq!(e("B", "E").line, LineKind::Dotted);
        assert_eq!(e("C", "F").line, LineKind::Thick);
        assert_eq!(e("A", "G").label, "yes");
        assert_eq!(e("A", "H").label, "no");
        assert_eq!(e("A", "H").head, Head::Arrow);
        for (a, b) in [("D", "I"), ("D", "J"), ("E", "I"), ("E", "J")] {
            e(a, b);
        }
        assert_eq!(e("X", "Y").tail, Head::Arrow);
        assert_eq!(e("X", "Y").head, Head::Arrow);
        assert_eq!(e("P", "Q").head, Head::Circle);
        assert_eq!(e("P", "R").head, Head::Cross);
        assert_eq!(e("S", "T").line, LineKind::Hidden);
        assert_eq!(e("U", "V").label, "maybe");
        assert_eq!(e("U", "V").line, LineKind::Dotted);
        assert_eq!(e("W", "Z").label, "quoted");
        assert_eq!(e("W", "Z").head, Head::None);
        e("Z", "A");
        assert_eq!(f.edges.len(), 18);
    }

    #[test]
    fn subgraphs() {
        let f = flow(
            "flowchart TB\n  subgraph api [API server]\n    a1[Handler] --> a2[(DB)]\n    subgraph inner\n      i1\n    end\n  end\n  subgraph \"Web app\"\n    w1\n  end\n  w1 --> api\n  c --> a1\n",
        );
        assert_eq!(f.groups.len(), 3);
        assert_eq!(f.groups[0].title, "API server");
        assert_eq!(f.groups[1].parent, Some(0));
        assert_eq!(f.groups[2].title, "Web app");
        assert_eq!(f.nodes[id_of(&f, "a1")].group, Some(0));
        assert_eq!(f.nodes[id_of(&f, "i1")].group, Some(1));
        assert_eq!(f.nodes[id_of(&f, "c")].group, None);
        // an edge to a subgraph goes to its first node; no stray "api" node
        assert!(!f.nodes.iter().any(|n| n.id == "api"));
        let (w1, a1) = (id_of(&f, "w1"), id_of(&f, "a1"));
        assert!(f.edges.iter().any(|e| e.from == w1 && e.to == a1));
    }

    #[test]
    fn rank_layout() {
        // a diamond with a cycle back to the top and a source that joins late
        let f = flow("graph TD\nA-->B\nA-->C\nB-->D\nC-->D\nD-->A\nS-->D\n");
        let z = flow_sizes(&f, &fake);
        let l = layout_flow(&f, &z);
        let y = |id: &str| l.nodes[id_of(&f, id)].center().y;
        let x = |id: &str| l.nodes[id_of(&f, id)].center().x;
        assert!(y("A") < y("B") && (y("B") - y("C")).abs() < 0.5 && y("C") < y("D"));
        // S sits one rank above D, not at the top
        assert!((y("S") - y("B")).abs() < 0.5, "{} {}", y("S"), y("B"));
        // no overlaps within a rank, B and C side by side
        assert!((x("B") - x("C")).abs() > z.nodes[0].x);
        for (i, a) in l.nodes.iter().enumerate() {
            for b in &l.nodes[i + 1..] {
                assert!(!a.shrink(1.0).intersects(*b), "{a:?} {b:?}");
            }
        }
        // the cycle's edge goes from D back up to A
        let k = f
            .edges
            .iter()
            .position(|e| e.from == id_of(&f, "D") && e.to == id_of(&f, "A"))
            .unwrap();
        let r = &l.edges[k];
        assert!(r.points.first().unwrap().y > r.points.last().unwrap().y);
        // everything inside the size
        let all = Rect::from_min_size(Pos2::ZERO, l.size);
        assert!(l.nodes.iter().all(|r| all.contains_rect(*r)));
    }

    #[test]
    fn layout_directions_and_labels() {
        let f = flow("flowchart LR\nA -->|a long label| B --> C\n");
        let z = flow_sizes(&f, &fake);
        let l = layout_flow(&f, &z);
        let c = |i: usize| l.nodes[i].center();
        assert!(c(0).x < c(1).x && c(1).x < c(2).x);
        assert!((c(0).y - c(1).y).abs() < 0.5);
        // the label sits between A and B, clear of both
        let lab = l.edges[0].label.unwrap();
        assert!(!lab.intersects(l.nodes[0]) && !lab.intersects(l.nodes[1]));
        assert!(lab.center().x > c(0).x && lab.center().x < c(1).x);
        let f = flow("flowchart BT\nA --> B\n");
        let l = layout_flow(&f, &flow_sizes(&f, &fake));
        assert!(l.nodes[0].center().y > l.nodes[1].center().y);
    }

    #[test]
    fn crossings_are_reduced() {
        // the second rank is written in the "wrong" order
        let f = flow("graph TD\nA-->D\nB-->C\nA-->X\nB-->Y\n");
        let z = flow_sizes(&f, &fake);
        let l = layout_flow(&f, &z);
        let x = |id: &str| l.nodes[id_of(&f, id)].center().x;
        // A's children on A's side, B's on B's
        assert_eq!(x("A") < x("B"), x("D") < x("C"));
        assert_eq!(x("A") < x("B"), x("X") < x("Y"));
    }

    #[test]
    fn subgraph_boxes_hold_their_nodes() {
        let f = flow(
            "flowchart TD\nsubgraph G [Group]\nb --> c\nend\na --> b\na --> d\nc --> e\nd --> e\n",
        );
        let l = layout_flow(&f, &flow_sizes(&f, &fake));
        let g = l.groups[0].unwrap();
        for id in ["b", "c"] {
            assert!(g.contains_rect(l.nodes[id_of(&f, id)]));
        }
        for id in ["a", "d", "e"] {
            assert!(!g.intersects(l.nodes[id_of(&f, id)]), "{id}");
        }
    }

    #[test]
    fn placement_keeps_order_and_gaps() {
        assert_eq!(place(&[0.0, 0.0], &[10.0]), vec![-5.0, 5.0]);
        assert_eq!(place(&[0.0, 50.0], &[10.0]), vec![0.0, 50.0]);
        let p = place(&[5.0, 0.0, 20.0], &[10.0, 10.0]);
        assert!(
            p[1] - p[0] >= 10.0 - 1e-4 && p[2] - p[1] >= 10.0 - 1e-4,
            "{p:?}"
        );
    }

    #[test]
    fn sequence_messages() {
        let src = "sequenceDiagram\n  autonumber\n  participant A as Alice\n  actor B as Bob\n  A->>B: Hello Bob\n  B-->>A: Hi\n  A->B: open\n  A-->B: dotted open\n  A-xB: lost\n  A--xB: lost too\n  A-)B: async\n  A->>+C: activate\n  C-->>-A: done\n  A->>A: think\n  Note right of B: a note\n  Note over A,B: spans\n  loop Every minute\n    A->>B: ping\n  end\n  alt ok\n    B->>A: yes\n  else failed\n    B->>A: no\n  end\n  opt maybe\n    A->>C: x\n  end\n";
        let Ok(Diagram::Seq(s)) = parse(src) else {
            panic!()
        };
        assert!(s.numbered);
        assert_eq!(
            s.actors.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["A", "B", "C"]
        );
        assert_eq!(s.actors[0].label, "Alice");
        assert!(s.actors[1].person && !s.actors[0].person);
        let msgs: Vec<(usize, usize, &str, bool, Tip)> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Msg {
                    from,
                    to,
                    text,
                    dotted,
                    tip,
                } => Some((*from, *to, text.as_str(), *dotted, *tip)),
                _ => None,
            })
            .collect();
        assert_eq!(msgs[0], (0, 1, "Hello Bob", false, Tip::Arrow));
        assert_eq!(msgs[1], (1, 0, "Hi", true, Tip::Arrow));
        assert_eq!(msgs[2].4, Tip::Open);
        assert_eq!((msgs[3].3, msgs[3].4), (true, Tip::Open));
        assert_eq!((msgs[4].3, msgs[4].4), (false, Tip::Cross));
        assert_eq!((msgs[5].3, msgs[5].4), (true, Tip::Cross));
        assert_eq!(msgs[6].4, Tip::Async);
        assert_eq!((msgs[7].0, msgs[7].1), (0, 2));
        assert_eq!((msgs[8].0, msgs[8].1), (2, 0));
        assert_eq!((msgs[9].0, msgs[9].1), (0, 0));
        assert!(s.items.contains(&Item::Note {
            left: 1,
            right: 1,
            side: NoteSide::Right,
            text: "a note".into()
        }));
        assert!(s.items.contains(&Item::Note {
            left: 0,
            right: 1,
            side: NoteSide::Over,
            text: "spans".into()
        }));
        let opens = s
            .items
            .iter()
            .filter(|i| matches!(i, Item::Open { .. }))
            .count();
        let closes = s.items.iter().filter(|i| **i == Item::Close).count();
        assert_eq!((opens, closes), (3, 3));
        assert!(s.items.contains(&Item::Else {
            label: "failed".into()
        }));

        let l = layout_seq(&s, &fake);
        assert!(l.x[0] < l.x[1] && l.x[1] < l.x[2]);
        // rows go down
        let ys: Vec<f32> = l
            .rows
            .iter()
            .filter_map(|r| match r {
                SeqRow::Msg { y, .. } | SeqRow::SelfMsg { y, .. } => Some(*y),
                SeqRow::Note(r) => Some(r.top()),
                SeqRow::None => None,
            })
            .collect();
        assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}");
        assert_eq!(l.blocks.len(), 3);
        assert_eq!(l.blocks[1].elses.len(), 1);
        assert!(l.size.x > l.x[2] && l.size.y > l.bottom);
    }

    #[test]
    fn long_messages_widen_the_gap() {
        let short = "sequenceDiagram\nA->>B: hi\n";
        let long = "sequenceDiagram\nA->>B: a much much longer message than that one\n";
        let gap = |src: &str| {
            let Ok(Diagram::Seq(s)) = parse(src) else {
                panic!()
            };
            let l = layout_seq(&s, &fake);
            l.x[1] - l.x[0]
        };
        assert!(gap(long) > gap(short) + 100.0);
        assert!(gap(long) >= 40.0 * 7.0);
    }

    #[test]
    fn pie_values() {
        let Ok(Diagram::Pie(p)) = parse(
            "pie showData title Pets adopted\n    \"Dogs\" : 386\n    \"Cats\" : 85.5\n    \"Rats\" : 15\n    bad line\n",
        ) else {
            panic!()
        };
        assert!(p.show_data);
        assert_eq!(p.title.as_deref(), Some("Pets adopted"));
        assert_eq!(
            p.slices,
            vec![
                ("Dogs".to_string(), 386.0),
                ("Cats".to_string(), 85.5),
                ("Rats".to_string(), 15.0)
            ]
        );
        let s = pie_slices(&[1.0, 1.0, 2.0]);
        assert_eq!(s.len(), 3);
        assert!((s[0].0 - 0.25).abs() < 1e-6 && (s[2].0 - 0.5).abs() < 1e-6);
        assert!((s[2].2 - TAU).abs() < 1e-4 && s[1].1 == s[0].2);
        let Ok(Diagram::Pie(p)) = parse("pie\ntitle On its own line\n\"A\": 1\n") else {
            panic!()
        };
        assert_eq!(p.title.as_deref(), Some("On its own line"));
        assert!(parse("pie\n").is_err());
    }

    #[test]
    fn xychart_series() {
        let Ok(Diagram::Xy(x)) = parse(
            "xychart-beta\n    title \"Sales Revenue\"\n    x-axis [jan, feb, \"mar 1\", apr]\n    y-axis \"Revenue (in $)\" 4000 --> 11000\n    bar [5000, 6000, 7500, 8200]\n    line \"Target\" [5500, 6500, x, 9000]\n",
        ) else {
            panic!()
        };
        assert_eq!(x.title.as_deref(), Some("Sales Revenue"));
        assert_eq!(x.x_labels, ["jan", "feb", "mar 1", "apr"]);
        assert_eq!(x.y_title.as_deref(), Some("Revenue (in $)"));
        assert_eq!(x.y_range, Some((4000.0, 11000.0)));
        assert_eq!(x.series.len(), 2);
        assert!(!x.series[0].line && x.series[1].line);
        assert_eq!(x.series[0].values, vec![5000.0, 6000.0, 7500.0, 8200.0]);
        assert_eq!(x.series[1].name, "Target");
        assert!(x.series[1].values[2].is_nan());
        assert_eq!(xy_range(&x), (4000.0, 11000.0, 2000.0));
        assert_eq!(series_name(&x, 0), "Bar");
        // no axes: labels 1..n, a range from 0 for bars
        let Ok(Diagram::Xy(x)) = parse("xychart-beta\nbar [3, 7, 12]\n") else {
            panic!()
        };
        assert_eq!(x.x_labels, ["1", "2", "3"]);
        let (lo, hi, step) = xy_range(&x);
        assert_eq!(lo, 0.0);
        assert!(hi >= 12.0 && step > 0.0);
        // a numeric x axis
        let Ok(Diagram::Xy(x)) =
            parse("xychart-beta\nx-axis \"Day\" 1 --> 5\nline [1, 2, 3, 4, 5]\n")
        else {
            panic!()
        };
        assert_eq!(x.x_title.as_deref(), Some("Day"));
        assert_eq!(x.x_labels, ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn ticks_and_numbers() {
        assert_eq!(nice_ticks(0.0, 12.0, 5), (0.0, 12.5, 2.5));
        assert_eq!(nice_ticks(0.0, 100.0, 5), (0.0, 100.0, 20.0));
        assert_eq!(fmt_num(11000.0, 1000.0), "11,000");
        assert_eq!(fmt_num(-1234567.0, 1.0), "-1,234,567");
        assert_eq!(fmt_num(2.5, 0.5), "2.5");
        assert_eq!(fmt_num(950.0, 50.0), "950");
        assert_eq!(short_num(85.5), "85.5");
        assert_eq!(short_num(12000.0), "12,000");
        assert_eq!(short_num(0.126), "0.13");
    }

    #[test]
    fn unsupported_and_cleaning() {
        assert_eq!(
            parse("classDiagram\nclass A").err().as_deref(),
            Some("classDiagram")
        );
        assert_eq!(parse("").err().as_deref(), Some(""));
        // front matter and %% directives
        let src = "---\ntitle: Hello\n---\n%%{init: {'theme':'dark'}}%%\nflowchart TD\nA-->B";
        assert_eq!(lines(src), ["flowchart TD", "A-->B"]);
        assert!(matches!(parse(src), Ok(Diagram::Flow(_))));
        assert_eq!(
            label_text("\"A #quot;q#quot; &amp; b<br/>c\""),
            "A \"q\" & b\nc"
        );
        assert_eq!(label_text("fa:fa-car Car"), "Car");
        assert_eq!(label_text("<b>bold</b> a < b"), "bold a < b");
        // Thai labels pass through
        let f = flow("graph TD\nก[เริ่มต้น] --> ข{ตัดสินใจ}\n");
        assert_eq!(f.nodes[0].label, "เริ่มต้น");
        assert_eq!(f.nodes[1].shape, NodeShape::Diamond);
    }
}
