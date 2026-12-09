//! A small GitHub-flavoured Markdown renderer for PR / issue text: headings, paragraphs, lists,
//! task lists, quotes, code blocks, tables, rules; **bold**, *italic*, `code`, ~~strike~~,
//! [links](…) and bare URLs. HTML comments are hidden and other tags are dropped (bots like
//! CodeRabbit wrap their reports in them).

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
            out.push(Block::Item(lvl, num, task, rest.trim().to_string()));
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

/// One wrapped paragraph with clickable links.
fn paragraph(ui: &mut egui::Ui, text: &str, size: f32, color: Color32) {
    let p = pal(ui);
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(60.0);
    let mut links: Vec<(usize, usize, String)> = Vec::new(); // char ranges
    let mut chars = 0usize;
    let base = TextFormat::simple(FontId::proportional(size), color);
    for span in inline(text) {
        let (t, fmt, link) = match span {
            Span::Text(t) => (t, base.clone(), None),
            Span::Bold(t) => (
                t,
                TextFormat {
                    color: p.text_strong,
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
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    let at = |pos: egui::Pos2| {
        let c = galley.cursor_from_pos(pos - rect.min).index.0;
        links
            .iter()
            .find(|(a, b, _)| c >= *a && c < *b)
            .map(|l| l.2.clone())
    };
    if let Some(pos) = resp.hover_pos() {
        if let Some(url) = at(pos) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            resp.clone().on_hover_text(&url);
        }
    }
    if resp.clicked() {
        if let Some(url) = resp.interact_pointer_pos().and_then(at) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
    ui.painter().galley(rect.min, galley, color);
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

/// Render Markdown into the remaining width.
pub fn show(ui: &mut egui::Ui, text: &str) {
    let p = pal(ui);
    let blocks = parse(text);
    if blocks.is_empty() {
        return;
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for b in &blocks {
            match b {
                Block::Heading(level, t) => {
                    let size = match level {
                        1 => 20.0,
                        2 => 17.5,
                        3 => 15.5,
                        _ => 14.0,
                    };
                    ui.add_space(2.0);
                    paragraph(ui, t, size, p.text_strong);
                    if *level <= 2 {
                        let w = ui.available_width();
                        let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, p.border);
                    }
                }
                Block::Para(t) => paragraph(ui, t, 13.5, p.text),
                Block::Item(level, num, task, t) => {
                    ui.horizontal_top(|ui| {
                        ui.add_space(4.0 + *level as f32 * 18.0);
                        match (task, num) {
                            (Some(done), _) => {
                                let mut d = *done;
                                ui.add_enabled(false, egui::Checkbox::without_text(&mut d));
                            }
                            (None, Some(n)) => {
                                ui.label(egui::RichText::new(format!("{n}.")).color(p.subtext));
                            }
                            (None, None) => {
                                ui.label(egui::RichText::new("•").color(p.subtext));
                            }
                        }
                        ui.vertical(|ui| paragraph(ui, t, 13.5, p.text));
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
                                    paragraph(ui, l, 13.0, p.subtext);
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
                        });
                }
                Block::Table(rows) => {
                    egui::Grid::new((
                        "md_table",
                        rows.len(),
                        rows.first().map(|r| r.join("|")).unwrap_or_default(),
                    ))
                    .striped(true)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        for (r, row) in rows.iter().enumerate() {
                            for cell in row {
                                if r == 0 {
                                    ui.label(
                                        egui::RichText::new(cell).strong().color(p.text_strong),
                                    );
                                } else {
                                    paragraph(ui, cell, 13.0, p.text);
                                }
                            }
                            ui.end_row();
                        }
                    });
                }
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
