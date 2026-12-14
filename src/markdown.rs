//! A small GitHub-flavoured Markdown renderer for PR / issue text: headings, paragraphs, lists,
//! task lists, quotes, code blocks, tables, rules; **bold**, *italic*, `code`, ~~strike~~,
//! [links](…) and bare URLs. HTML comments are hidden and other tags are dropped (bots like
//! CodeRabbit wrap their reports in them). ```` ```mermaid ```` blocks are drawn as diagrams
//! (`mermaid.rs`); `show_hooked` lets a caller add to each code block (▶ Run in agent chats).

use crate::theme::{self, pal};
use eframe::egui;
use egui::text::{LayoutJob, TextFormat};
use egui::{vec2, Color32, FontId, Sense, Stroke};

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(usize, String),
    Para(String),
    /// (indent level, marker: None = bullet / Some(n) = numbered, task: None / Some(done), text)
    Item(usize, Option<u32>, Option<bool>, String),
    Quote(String),
    /// A fenced code block: its text and the fence's language ("" = none).
    Code(String, String),
    Table(Vec<Vec<String>>),
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text(String),
    Bold(String),
    Italic(String),
    Strike(String),
    Code(String),
    Link(String, String),
}

/// Remove `<!-- … -->` comments and HTML tags (keeping the text between tags).
pub fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        match rest[i..].find("-->") {
            Some(j) => rest = &rest[i + j + 3..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    // tags: <tag …> or </tag>, only when it looks like one (letter or / after '<')
    let mut clean = String::with_capacity(out.len());
    let mut in_code = false;
    for line in out.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
        }
        if in_code {
            clean.push_str(line);
            continue;
        }
        let mut chars = line.char_indices().peekable();
        let mut last = 0;
        while let Some((i, c)) = chars.next() {
            if c == '<' {
                let next = line[i + 1..].chars().next();
                if next.is_some_and(|n| n.is_ascii_alphabetic() || n == '/') {
                    if let Some(end) = line[i..].find('>') {
                        clean.push_str(&line[last..i]);
                        let tag = line[i + 1..i + end].trim_start_matches('/').to_lowercase();
                        if tag.starts_with("br") {
                            clean.push(' ');
                        }
                        last = i + end + 1;
                        while chars.peek().is_some_and(|(j, _)| *j < last) {
                            chars.next();
                        }
                    }
                }
            }
        }
        clean.push_str(&line[last..]);
    }
    clean
}

fn list_marker(line: &str) -> Option<(usize, Option<u32>, &str)> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    for m in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(m) {
            return Some((indent / 2, None, rest));
        }
    }
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && digits.len() < 4 {
        let rest = &t[digits.len()..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((indent / 2, digits.parse().ok(), rest));
        }
    }
    None
}

/// A line right after a list item that's more of its text (not blank, not another item or
/// block).
fn continues_item(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty()
        && list_marker(line).is_none()
        && !t.starts_with('#')
        && !t.starts_with("```")
        && !t.starts_with("~~~")
        && !t.starts_with('>')
        && !t.starts_with('|')
        && !is_rule(t)
}

fn is_rule(t: &str) -> bool {
    let t: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

fn table_row(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

pub fn parse(text: &str) -> Vec<Block> {
    let text = strip_html(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Para(
                para.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" "),
            ));
            para.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            flush(&mut para, &mut out);
            let fence = &t[..3];
            let lang = t[3..].split_whitespace().next().unwrap_or("").to_string();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            out.push(Block::Code(code.join("\n"), lang));
            i += 1;
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut out);
        } else if let Some(h) = t
            .strip_prefix('#')
            .map(|_| t.chars().take_while(|c| *c == '#').count())
            .filter(|n| *n <= 6 && t[*n..].starts_with(' '))
        {
            flush(&mut para, &mut out);
            out.push(Block::Heading(
                h,
                t[h..].trim().trim_end_matches('#').trim().to_string(),
            ));
        } else if is_rule(t) && para.is_empty() {
            out.push(Block::Rule);
        } else if let Some(q) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            let mut quote = vec![q.trim().to_string()];
            while i + 1 < lines.len() && lines[i + 1].trim().starts_with('>') {
                i += 1;
                quote.push(lines[i].trim()[1..].trim().to_string());
            }
            // inside a quote: keep line breaks between non-empty lines
            let joined = quote
                .iter()
                .filter(|l| !l.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if !joined.trim().is_empty() {
                out.push(Block::Quote(joined));
            }
        } else if t.starts_with('|')
            && i + 1 < lines.len()
            && lines[i + 1].trim().starts_with('|')
            && lines[i + 1].contains("-")
            && lines[i + 1].chars().all(|c| "|-: ".contains(c))
        {
            flush(&mut para, &mut out);
            let mut rows = vec![table_row(t)];
            i += 2;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(table_row(lines[i]));
                i += 1;
            }
            out.push(Block::Table(rows));
            continue;
        } else if let Some((lvl, num, rest)) = list_marker(line) {
            flush(&mut para, &mut out);
            let (task, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
                (Some(false), r)
            } else if let Some(r) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                (Some(true), r)
            } else {
                (None, rest)
            };
            // its next lines, indented or not, until a blank line or another block
            let mut text = rest.trim().to_string();
            while i + 1 < lines.len() && continues_item(lines[i + 1]) {
                i += 1;
                text.push(' ');
                text.push_str(lines[i].trim());
            }
            out.push(Block::Item(lvl, num, task, text));
        } else {
            para.push(line);
        }
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

/// Split one line of text into styled spans.
pub fn inline(s: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut text = String::new();
    let b = s.as_bytes();
    let mut i = 0;
    let push_text = |text: &mut String, out: &mut Vec<Span>| {
        if !text.is_empty() {
            out.push(Span::Text(std::mem::take(text)));
        }
    };
    while i < s.len() {
        let rest = &s[i..];
        let delim = |d: &str| -> Option<(String, usize)> {
            let inner = rest.strip_prefix(d)?;
            let end = inner.find(d)?;
            (end > 0 && !inner[..end].starts_with(' '))
                .then(|| (inner[..end].to_string(), d.len() * 2 + end))
        };
        if rest.starts_with('`') {
            if let Some((c, n)) = delim("`") {
                push_text(&mut text, &mut out);
                out.push(Span::Code(c));
                i += n;
                continue;
            }
        }
        if rest.starts_with("**") || rest.starts_with("__") {
            if let Some((c, n)) = delim(&rest[..2]) {
                push_text(&mut text, &mut out);
                out.push(Span::Bold(c));
                i += n;
                continue;
            }
        }
        if rest.starts_with("~~") {
            if let Some((c, n)) = delim("~~") {
                push_text(&mut text, &mut out);
                out.push(Span::Strike(c));
                i += n;
                continue;
            }
        }
        if (rest.starts_with('*') || rest.starts_with('_'))
            && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
        {
            if let Some((c, n)) = delim(&rest[..1]) {
                push_text(&mut text, &mut out);
                out.push(Span::Italic(c));
                i += n;
                continue;
            }
        }
        if rest.starts_with('[') {
            if let Some(close) = rest.find("](") {
                if let Some(end) = rest[close + 2..].find(')') {
                    let label = &rest[1..close];
                    let url = &rest[close + 2..close + 2 + end];
                    if !label.contains('[') && !url.contains(' ') {
                        push_text(&mut text, &mut out);
                        out.push(Span::Link(label.to_string(), url.to_string()));
                        i += close + 3 + end;
                        continue;
                    }
                }
            }
        }
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == ')' || c == '>' || c == '"')
                .unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ';', ':']);
            push_text(&mut text, &mut out);
            out.push(Span::Link(url.to_string(), url.to_string()));
            i += url.len();
            continue;
        }
        let c = rest.chars().next().unwrap();
        text.push(c);
        i += c.len_utf8();
    }
    push_text(&mut text, &mut out);
    out
}

/// Type size and spacing of rendered Markdown.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    /// Body text size (headings scale from it).
    pub body: f32,
    /// Space between blocks.
    pub gap: f32,
    /// Line height, as a multiple of the text size.
    pub line: f32,
}

impl Style {
    /// PR / issue text, previews.
    pub const DEFAULT: Style = Style {
        body: 13.5,
        gap: 6.0,
        line: 1.35,
    };
    /// An agent's answer in a chat: bigger and airier, for reading at length.
    pub const CHAT: Style = Style {
        body: 15.0,
        gap: 11.0,
        line: 1.55,
    };
}

/// One wrapped paragraph with clickable links.
fn paragraph(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, line: f32) {
    let (job, links) = inline_job(
        ui,
        text,
        size,
        color,
        ui.available_width().max(60.0),
        false,
        line,
    );
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    links_at(ui, &resp, rect, &galley, &links);
    ui.painter().galley(rect.min, galley, color);
}

/// Char ranges of the links in a laid-out text, with their URLs.
type Links = Vec<(usize, usize, String)>;

/// A line of Markdown text as one job wrapping at `wrap` (`strong`: a table header; `line` =
/// line height as a multiple of `size`, 0 = the font's own).
fn inline_job(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    wrap: f32,
    strong: bool,
    line: f32,
) -> (LayoutJob, Links) {
    let p = pal(ui);
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let mut links: Links = Vec::new();
    let mut chars = 0usize;
    let weight = |w: f32| egui::epaint::text::VariationCoords::new([(b"wght", w)]);
    let base = TextFormat {
        coords: if strong {
            weight(theme::SEMIBOLD)
        } else {
            Default::default()
        },
        line_height: (line > 0.0).then_some((size * line).round()),
        ..TextFormat::simple(FontId::proportional(size), color)
    };
    for span in inline(text) {
        let (t, fmt, link) = match span {
            Span::Text(t) => (t, base.clone(), None),
            Span::Bold(t) => (
                t,
                TextFormat {
                    color: p.text_strong,
                    coords: weight(theme::BOLD),
                    ..base.clone()
                },
                None,
            ),
            Span::Italic(t) => (
                t,
                TextFormat {
                    italics: true,
                    ..base.clone()
                },
                None,
            ),
            Span::Strike(t) => (
                t,
                TextFormat {
                    strikethrough: Stroke::new(1.0, color),
                    ..base.clone()
                },
                None,
            ),
            Span::Code(t) => (
                t,
                TextFormat {
                    font_id: FontId::monospace(size - 1.0),
                    background: theme::alpha(p.text, 0.10),
                    coords: Default::default(),
                    ..base.clone()
                },
                None,
            ),
            Span::Link(t, url) => (
                t,
                TextFormat {
                    color: p.accent_hover,
                    underline: Stroke::new(1.0, theme::alpha(p.accent_hover, 0.5)),
                    ..base.clone()
                },
                Some(url),
            ),
        };
        let n = t.chars().count();
        if let Some(url) = link {
            links.push((chars, chars + n, url));
        }
        chars += n;
        job.append(&t, 0.0, fmt);
    }
    (job, links)
}

/// Links in a galley drawn at `rect`: the hand pointer + URL on hover, opened on click.
fn links_at(
    ui: &egui::Ui,
    resp: &egui::Response,
    rect: egui::Rect,
    galley: &egui::Galley,
    links: &Links,
) {
    if links.is_empty() {
        return;
    }
    let at = |pos: egui::Pos2| {
        let c = galley.cursor_from_pos(pos - rect.min).index.0;
        links
            .iter()
            .find(|(a, b, _)| c >= *a && c < *b)
            .map(|l| l.2.clone())
    };
    if let Some(url) = resp.hover_pos().filter(|p| rect.contains(*p)).and_then(at) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        resp.clone().on_hover_text(&url);
    }
    if resp.clicked() {
        if let Some(url) = resp
            .interact_pointer_pos()
            .filter(|p| rect.contains(*p))
            .and_then(at)
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
}

/// Column widths of a table: as wide as their text when it all fits, else each gets at least
/// its `min` (its longest word, capped) and the rest is shared by how much more each wants.
/// `None` = even the minimums don't fit (the table scrolls sideways at those).
pub fn col_widths(natural: &[f32], min: &[f32], avail: f32) -> (Vec<f32>, bool) {
    let total: f32 = natural.iter().sum();
    if total <= avail {
        return (natural.to_vec(), true);
    }
    let mins: Vec<f32> = natural.iter().zip(min).map(|(n, m)| m.min(*n)).collect();
    let min_total: f32 = mins.iter().sum();
    if min_total >= avail {
        return (mins, false);
    }
    let want: Vec<f32> = natural.iter().zip(&mins).map(|(n, m)| n - m).collect();
    let want_total: f32 = want.iter().sum::<f32>().max(1.0);
    let share = (avail - min_total) / want_total;
    (
        mins.iter().zip(&want).map(|(m, w)| m + w * share).collect(),
        true,
    )
}

const CELL_X: f32 = 10.0;
const CELL_Y: f32 = 6.0;
/// A column is never squeezed narrower than its longest word, up to this.
const MIN_COL: f32 = 110.0;

fn cell(row: &[String], c: usize) -> &str {
    row.get(c).map(String::as_str).unwrap_or("")
}

/// A table: a header row, wrapped cells in columns that share the width by their text, rows
/// with a rule between them, all in a rounded frame.
fn table(ui: &mut egui::Ui, rows: &[Vec<String>]) {
    let p = pal(ui);
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    let size = 13.0;
    let mut natural = vec![0.0f32; cols];
    let mut min = vec![24.0f32; cols];
    for (r, row) in rows.iter().enumerate() {
        for (c, (n, m)) in natural.iter_mut().zip(min.iter_mut()).enumerate() {
            let text = cell(row, c);
            let (job, _) = inline_job(ui, text, size, p.text, f32::INFINITY, r == 0, 0.0);
            *n = n.max(ui.painter().layout_job(job).size().x + 1.0);
            for word in text.split_whitespace() {
                let (job, _) = inline_job(ui, word, size, p.text, f32::INFINITY, r == 0, 0.0);
                *m = m.max(ui.painter().layout_job(job).size().x.min(MIN_COL) + 1.0);
            }
        }
    }
    let avail = ui.available_width() - 2.0 * CELL_X * cols as f32 - 2.0;
    let (widths, fits) = col_widths(&natural, &min, avail.max(40.0));
    let table_w: f32 = widths.iter().sum::<f32>() + 2.0 * CELL_X * cols as f32;
    let draw = |ui: &mut egui::Ui| {
        let top = ui.cursor().min;
        let frame = ui.painter().add(egui::Shape::Noop);
        for (r, row) in rows.iter().enumerate() {
            let cells: Vec<(std::sync::Arc<egui::Galley>, Links)> = (0..cols)
                .map(|c| {
                    let color = if r == 0 { p.text_strong } else { p.text };
                    let (job, links) = inline_job(
                        ui,
                        cell(row, c),
                        size,
                        color,
                        widths[c].max(8.0),
                        r == 0,
                        1.3,
                    );
                    (ui.painter().layout_job(job), links)
                })
                .collect();
            let h = cells.iter().map(|(g, _)| g.size().y).fold(0.0, f32::max) + 2.0 * CELL_Y;
            let (rect, resp) = ui.allocate_exact_size(vec2(table_w, h), Sense::click());
            if r == 0 {
                ui.painter().rect_filled(
                    rect,
                    egui::CornerRadius {
                        nw: 8,
                        ne: 8,
                        sw: 0,
                        se: 0,
                    },
                    p.surface0,
                );
            } else if r % 2 == 0 {
                ui.painter()
                    .rect_filled(rect, 0.0, theme::alpha(p.surface0, 0.5));
            }
            if r + 1 < rows.len() {
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom(),
                    Stroke::new(1.0, if r == 0 { p.border_strong } else { p.border }),
                );
            }
            let mut x = rect.left();
            for (c, (g, links)) in cells.into_iter().enumerate() {
                let at = egui::pos2(x + CELL_X, rect.top() + CELL_Y);
                let crect = egui::Rect::from_min_size(at, g.size());
                links_at(ui, &resp, crect, &g, &links);
                ui.painter().galley(at, g, p.text);
                x += widths[c] + 2.0 * CELL_X;
            }
        }
        let bottom = ui.cursor().min.y;
        let outer = egui::Rect::from_min_max(top, egui::pos2(top.x + table_w, bottom));
        ui.painter().set(
            frame,
            egui::Shape::rect_stroke(
                outer,
                8.0,
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            ),
        );
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if fits {
            draw(ui);
        } else {
            egui::ScrollArea::horizontal()
                .id_salt(("md_table", rows.len(), cell(&rows[0], 0)))
                .show(ui, |ui| draw(ui));
        }
    });
}

/// A code block's text with syntax colours by its fence language (cached per block; plain
/// until the syntax set has loaded).
fn code_job(ui: &egui::Ui, code: &str, lang: &str, p: &theme::Palette) -> LayoutJob {
    use std::hash::{Hash, Hasher};
    let font = FontId::monospace(12.5);
    let fmt = |c: Color32| TextFormat::simple(font.clone(), c);
    let plain = |code: &str| {
        let mut j = LayoutJob::default();
        j.append(code, 0.0, fmt(p.text));
        j
    };
    if lang.trim().is_empty() {
        return plain(code);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (code, lang).hash(&mut h);
    let id = egui::Id::unique(("md_code_hl", h.finish()));
    let ctx = ui.ctx();
    let spans =
        match ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<crate::highlight::LineSpans>>>(id)) {
            Some(s) => s,
            None => match crate::highlight::code_block(lang, code) {
                Some(s) => {
                    let s = std::sync::Arc::new(s);
                    ctx.data_mut(|d| d.insert_temp(id, s.clone()));
                    s
                }
                None => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    return plain(code);
                }
            },
        };
    if spans.is_empty() {
        return plain(code);
    }
    let mut j = LayoutJob::default();
    for (n, line) in code.lines().enumerate() {
        if n > 0 {
            j.append("\n", 0.0, fmt(p.text));
        }
        let mut pos = 0usize;
        for sp in spans.get(n).and_then(|s| s.as_deref()).unwrap_or(&[]) {
            let (a, b) = (sp.start as usize, (sp.end as usize).min(line.len()));
            if a < pos || a >= b || !line.is_char_boundary(a) || !line.is_char_boundary(b) {
                continue;
            }
            if a > pos {
                j.append(&line[pos..a], 0.0, fmt(p.text));
            }
            j.append(
                &line[a..b],
                0.0,
                fmt(crate::highlight::tok_color(sp.tok, p.dark, p.text)),
            );
            pos = b;
        }
        if pos < line.len() {
            j.append(&line[pos..], 0.0, fmt(p.text));
        }
    }
    j
}

/// A fenced code block in a frame (syntax colours by its language); its rect.
fn code_block(ui: &mut egui::Ui, c: &str, lang: &str, p: &theme::Palette) -> egui::Rect {
    let job = code_job(ui, c, lang, p);
    egui::Frame::new()
        .fill(p.crust)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt(c.len() as u64 ^ 0x5eed)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(job).extend());
                });
        })
        .response
        .rect
}

/// A code block of the text, just drawn — what [`show_hooked`]'s hook gets.
pub struct CodeInfo<'a> {
    /// Its number among the text's code blocks (0, 1, …).
    pub index: usize,
    /// The fence's language as written ("" = none).
    pub lang: &'a str,
    pub code: &'a str,
    /// Where it was drawn (its frame — a Mermaid block's diagram card).
    pub rect: egui::Rect,
}

/// Render Markdown into the remaining width.
pub fn show(ui: &mut egui::Ui, text: &str) {
    show_with(ui, text, Style::DEFAULT);
}

/// Render Markdown with this type size and spacing (`Style::CHAT` in agent chats).
pub fn show_with(ui: &mut egui::Ui, text: &str, st: Style) {
    show_hooked(ui, text, st, &mut |_, _| {});
}

/// [`show_with`], calling `hook` right after each code block is drawn (agent chats put ▶ Run
/// over shell blocks and their output under them). ```` ```mermaid ```` blocks are drawn as
/// diagrams (`mermaid::show`); the ones it can't draw show as code with a note.
pub fn show_hooked(
    ui: &mut egui::Ui,
    text: &str,
    st: Style,
    hook: &mut dyn FnMut(&mut egui::Ui, &CodeInfo),
) {
    let p = pal(ui);
    let blocks = parse(text);
    if blocks.is_empty() {
        return;
    }
    let body = st.body;
    let mut code_n = 0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = st.gap;
        for (k, b) in blocks.iter().enumerate() {
            match b {
                Block::Heading(level, t) => {
                    let size = match level {
                        1 => body * 1.45,
                        2 => body * 1.28,
                        3 => body * 1.13,
                        _ => body * 1.03,
                    };
                    // a heading starts a new part: more room above than below
                    if k > 0 {
                        ui.add_space(st.gap * 0.6);
                    }
                    // semibold, `code` and links still work in it
                    let (job, links) = inline_job(
                        ui,
                        t,
                        size,
                        p.text_strong,
                        ui.available_width().max(60.0),
                        true,
                        1.25,
                    );
                    let g = ui.painter().layout_job(job);
                    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
                    links_at(ui, &resp, r, &g, &links);
                    ui.painter().galley(r.min, g, p.text_strong);
                    if *level <= 2 {
                        let w = ui.available_width();
                        let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, p.border);
                    }
                }
                Block::Para(t) => paragraph(ui, t, body, p.text, st.line),
                Block::Item(level, num, task, t) => {
                    // the items of one list sit closer than paragraphs
                    if matches!(blocks.get(k.wrapping_sub(1)), Some(Block::Item(..))) {
                        ui.add_space(-st.gap * 0.45);
                    }
                    ui.horizontal_top(|ui| {
                        ui.add_space(4.0 + *level as f32 * 18.0);
                        match (task, num) {
                            (Some(done), _) => {
                                let mut d = *done;
                                ui.add_enabled(false, egui::Checkbox::without_text(&mut d));
                            }
                            (None, Some(n)) => {
                                ui.label(
                                    egui::RichText::new(format!("{n}."))
                                        .size(body)
                                        .color(p.subtext),
                                );
                            }
                            (None, None) => {
                                ui.label(egui::RichText::new("•").size(body).color(p.subtext));
                            }
                        }
                        ui.vertical(|ui| paragraph(ui, t, body, p.text, st.line));
                    });
                }
                Block::Quote(t) => {
                    egui::Frame::new()
                        .stroke(Stroke::NONE)
                        .inner_margin(egui::Margin {
                            left: 10,
                            right: 0,
                            top: 2,
                            bottom: 2,
                        })
                        .show(ui, |ui| {
                            let top = ui.cursor().min;
                            ui.vertical(|ui| {
                                for l in t.lines() {
                                    paragraph(ui, l, body - 0.5, p.subtext, st.line);
                                }
                            });
                            let bottom = ui.min_rect().bottom();
                            ui.painter().rect_filled(
                                egui::Rect::from_min_max(
                                    egui::pos2(top.x - 10.0, top.y),
                                    egui::pos2(top.x - 7.0, bottom),
                                ),
                                1.0,
                                p.border_strong,
                            );
                        });
                }
                Block::Code(c, lang) => {
                    let rect = if lang.eq_ignore_ascii_case("mermaid") {
                        match crate::mermaid::show(ui, c) {
                            crate::mermaid::Shown::Drawn(r) => r,
                            crate::mermaid::Shown::Unsupported(kind) => {
                                let r = code_block(ui, c, lang, p);
                                let note = if kind.is_empty() {
                                    "This Mermaid diagram can't be drawn here — shown as text."
                                        .to_string()
                                } else {
                                    format!("Mermaid “{kind}” diagrams aren't drawn here — shown as text.")
                                };
                                ui.add_space(-st.gap * 0.6);
                                ui.label(egui::RichText::new(note).size(11.0).color(p.faint));
                                r
                            }
                        }
                    } else {
                        code_block(ui, c, lang, p)
                    };
                    hook(
                        ui,
                        &CodeInfo {
                            index: code_n,
                            lang,
                            code: c,
                            rect,
                        },
                    );
                    code_n += 1;
                }
                Block::Table(rows) => table(ui, rows),
                Block::Rule => {
                    let w = ui.available_width();
                    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                    ui.painter().rect_filled(r, 0.0, p.border);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks() {
        let md = "# Title\n\nSome *text*\ncontinues.\n\n- [x] done\n- [ ] todo\n  - nested\n1. first\n\n> quote\n> more\n\n```rust\nlet x = 1;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n";
        let b = parse(md);
        assert_eq!(
            b,
            [
                Block::Heading(1, "Title".into()),
                Block::Para("Some *text* continues.".into()),
                Block::Item(0, None, Some(true), "done".into()),
                Block::Item(0, None, Some(false), "todo".into()),
                Block::Item(1, None, None, "nested".into()),
                Block::Item(0, Some(1), None, "first".into()),
                Block::Quote("quote\nmore".into()),
                Block::Code("let x = 1;".into(), "rust".into()),
                Block::Table(vec![
                    vec!["a".into(), "b".into()],
                    vec!["1".into(), "2".into()]
                ]),
                Block::Rule,
            ]
        );
    }

    #[test]
    fn table_columns_share_the_width() {
        // fits: as wide as the text
        assert_eq!(
            col_widths(&[50.0, 80.0], &[30.0, 40.0], 300.0),
            (vec![50.0, 80.0], true)
        );
        // too wide: every column keeps its minimum, the rest by how much more each wants
        let (w, fits) = col_widths(&[100.0, 700.0], &[60.0, 100.0], 400.0);
        assert!(fits);
        assert!((w.iter().sum::<f32>() - 400.0).abs() < 0.01);
        assert!(w[0] >= 60.0 && w[1] > w[0] * 2.0, "{w:?}");
        // not even the minimums: those, scrolled sideways
        assert_eq!(
            col_widths(&[200.0, 200.0], &[150.0, 150.0], 200.0),
            (vec![150.0, 150.0], false)
        );
    }

    #[test]
    fn list_items_keep_their_next_lines() {
        let md = "1. **Bold** first line\n   more of it\nlazy too\n2. second\n\nAfter.\n- a\n# H";
        assert_eq!(
            parse(md),
            [
                Block::Item(
                    0,
                    Some(1),
                    None,
                    "**Bold** first line more of it lazy too".into()
                ),
                Block::Item(0, Some(2), None, "second".into()),
                Block::Para("After.".into()),
                Block::Item(0, None, None, "a".into()),
                Block::Heading(1, "H".into()),
            ]
        );
    }

    #[test]
    fn spans() {
        assert_eq!(
            inline("**Bold** and *it* `code` ~~no~~ [link](https://x.io) see https://a.b/c."),
            [
                Span::Bold("Bold".into()),
                Span::Text(" and ".into()),
                Span::Italic("it".into()),
                Span::Text(" ".into()),
                Span::Code("code".into()),
                Span::Text(" ".into()),
                Span::Strike("no".into()),
                Span::Text(" ".into()),
                Span::Link("link".into(), "https://x.io".into()),
                Span::Text(" see ".into()),
                Span::Link("https://a.b/c".into(), "https://a.b/c".into()),
                Span::Text(".".into()),
            ]
        );
        // snake_case words aren't italics; Thai passes through
        assert_eq!(
            inline("my_var_name ภาษาไทย"),
            [Span::Text("my_var_name ภาษาไทย".into())]
        );
    }

    #[test]
    fn html_comments_and_tags_are_hidden() {
        let s = "<!-- hidden\nlines -->Shown <details><summary>Sum</summary>body</details> a < b\n```\n<keep>\n```\n";
        assert_eq!(strip_html(s), "Shown Sumbody a < b\n```\n<keep>\n```\n");
    }
}
