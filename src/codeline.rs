//! Painting one line of code in a diff or blame row: tabs expanded to tab stops, optional
//! visible whitespace (· spaces, → tabs, trailing whitespace marked, a CR badge for `\r\n`
//! endings), syntax colours ([`crate::highlight`]) and word-diff highlights
//! ([`crate::wordiff`] ranges) drawn under the text so both stay visible.

use crate::highlight::{tok_color, Span, Tok};
use crate::theme::{alpha, Palette};
use eframe::egui;
use egui::{pos2, text::CCursor, Color32, FontId, Rect};
use std::ops::Range;

/// How lines are painted (read once per frame from the palette and the diff options).
pub struct Look {
    pub font: FontId,
    pub dark: bool,
    pub faint: Color32,
    /// Word-diff fill on added / removed lines.
    pub add_word: Color32,
    pub del_word: Color32,
    pub trailing: Color32,
    pub tab: usize,
    pub show_ws: bool,
}

impl Look {
    pub fn new(pl: &Palette, font: FontId) -> Look {
        let p = crate::diffopts::get();
        let dark = pl.dark;
        Look {
            font,
            dark,
            faint: pl.faint,
            add_word: alpha(pl.green, if dark { 0.38 } else { 0.30 }),
            del_word: alpha(pl.red, if dark { 0.38 } else { 0.30 }),
            trailing: alpha(pl.orange, if dark { 0.30 } else { 0.25 }),
            tab: p.tab_width.max(1) as usize,
            show_ws: p.show_ws,
        }
    }
}

/// A line as painted.
#[derive(Debug, PartialEq)]
pub struct Display {
    pub text: String,
    /// Byte offset in `text` for every byte offset of the source line (and its end).
    pub at: Vec<usize>,
    /// Source byte offset where trailing spaces / tabs start, if any.
    pub trailing: Option<usize>,
}

/// Tabs → spaces up to the next tab stop; with `show_ws`, spaces become `·` and a tab starts
/// with `→`. Columns count characters.
pub fn display(src: &str, tab: usize, show_ws: bool) -> Display {
    let tab = tab.max(1);
    let mut text = String::with_capacity(src.len() + 8);
    let mut at = vec![0; src.len() + 1];
    let mut col = 0usize;
    for (b, ch) in src.char_indices() {
        let start = text.len();
        match ch {
            '\t' => {
                let n = tab - col % tab;
                if show_ws {
                    text.push('→');
                    text.extend(std::iter::repeat_n(' ', n - 1));
                } else {
                    text.extend(std::iter::repeat_n(' ', n));
                }
                col += n;
            }
            ' ' if show_ws => {
                text.push('·');
                col += 1;
            }
            c => {
                text.push(c);
                col += 1;
            }
        }
        for slot in &mut at[b..b + ch.len_utf8()] {
            *slot = start;
        }
    }
    at[src.len()] = text.len();
    let kept = src.trim_end_matches([' ', '\t']).len();
    Display {
        text,
        at,
        trailing: (kept < src.len()).then_some(kept),
    }
}

/// Display-text colour runs (byte ranges of `d.text`) for the source line `src`.
fn runs(
    src: &str,
    d: &Display,
    spans: &[Span],
    look: &Look,
    base: Color32,
) -> Vec<(Range<usize>, Color32)> {
    let mut out: Vec<(Range<usize>, Color32)> = Vec::new();
    let mut si = 0;
    for (b, ch) in src.char_indices() {
        while si < spans.len() && (spans[si].end as usize) <= b {
            si += 1;
        }
        let tok = spans
            .get(si)
            .filter(|s| s.start as usize <= b)
            .map_or(Tok::Plain, |s| s.tok);
        let color = if look.show_ws && (ch == ' ' || ch == '\t') {
            look.faint
        } else if tok == Tok::Plain {
            base
        } else {
            tok_color(tok, look.dark, base)
        };
        let r = d.at[b]..d.at[b + ch.len_utf8()];
        match out.last_mut() {
            Some((last, c)) if *c == color && last.end == r.start => last.end = r.end,
            _ => out.push((r, color)),
        }
    }
    out
}

/// What to paint for one code line.
pub struct Line<'a> {
    /// `+` / `-` / ` ` in unified diffs (painted in the line's base colour).
    pub prefix: &'a str,
    pub text: &'a str,
    /// The line ended in `\r\n`.
    pub cr: bool,
    /// Word-diff ranges (bytes of `text`) and their fill.
    pub words: &'a [Range<usize>],
    pub word_fill: Color32,
    pub spans: Option<&'a [Span]>,
    pub base: Color32,
}

/// Paints `line` with its left edge at `x`, vertically centred in `row`.
pub fn paint(painter: &egui::Painter, row: Rect, x: f32, line: &Line, look: &Look) {
    let d = display(line.text, look.tab, look.show_ws);
    let mut job = egui::text::LayoutJob::default();
    let fmt = |color: Color32| egui::TextFormat {
        font_id: look.font.clone(),
        color,
        ..Default::default()
    };
    if !line.prefix.is_empty() {
        job.append(line.prefix, 0.0, fmt(line.base));
    }
    for (r, color) in runs(line.text, &d, line.spans.unwrap_or(&[]), look, line.base) {
        job.append(&d.text[r], 0.0, fmt(color));
    }
    let galley = painter.layout_job(job);
    let top = row.center().y - galley.size().y / 2.0;
    let pre = line.prefix.chars().count();
    let x_at = |src_byte: usize| {
        let disp = d.at[src_byte.min(line.text.len())];
        let ci = pre + d.text[..disp].chars().count();
        x + galley.pos_from_cursor(CCursor::new(ci)).min.x
    };
    let band = |x0: f32, x1: f32| {
        Rect::from_min_max(pos2(x0, row.top() + 1.0), pos2(x1, row.bottom() - 1.0))
    };
    for r in line.words {
        if r.start < r.end
            && line.text.is_char_boundary(r.start)
            && line.text.is_char_boundary(r.end.min(line.text.len()))
        {
            painter.rect_filled(band(x_at(r.start), x_at(r.end)), 2.0, line.word_fill);
        }
    }
    if look.show_ws {
        if let Some(t) = d.trailing {
            painter.rect_filled(band(x_at(t), x_at(line.text.len())), 2.0, look.trailing);
        }
    }
    let end_x = x + galley.size().x;
    painter.galley(pos2(x, top), galley, line.base);
    if look.show_ws && line.cr {
        let font = FontId::monospace(look.font.size * 0.72);
        let g = painter.layout_no_wrap("CR".into(), font, look.faint);
        let r = Rect::from_min_size(
            pos2(end_x + 3.0, row.center().y - g.size().y / 2.0 - 1.0),
            g.size() + egui::vec2(6.0, 2.0),
        );
        painter.rect_stroke(
            r,
            3.0,
            (1.0, alpha(look.faint, 0.7)),
            egui::StrokeKind::Inside,
        );
        painter.galley(r.min + egui::vec2(3.0, 1.0), g, look.faint);
    }
}

/// Characters a line takes on screen (tabs expanded), for content widths.
pub fn columns(src: &str, tab: usize) -> usize {
    let tab = tab.max(1);
    src.chars().fold(0, |col, c| {
        if c == '\t' {
            col + tab - col % tab
        } else {
            col + 1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_go_to_tab_stops() {
        let d = display("a\tbc\td", 4, false);
        assert_eq!(d.text, "a   bc  d");
        assert_eq!(d.at[1], 1); // the tab starts right after "a"
        assert_eq!(d.at[2], 4); // "b" lands on column 4
        assert_eq!(&d.text[d.at[5]..], "d");
        assert_eq!(d.at[6], d.text.len());
        assert_eq!(display("\tx", 8, false).text, format!("{}x", " ".repeat(8)));
        assert_eq!(display("\tx", 2, false).text, "  x");
        assert_eq!(columns("a\tbc\td", 4), 9);
        assert_eq!(columns("ราคา\t1", 4), 9);
    }

    #[test]
    fn whitespace_is_made_visible() {
        let d = display("if x  \t", 4, true);
        assert_eq!(d.text, "if·x··→ ");
        assert_eq!(d.trailing, Some(4));
        // byte offsets map onto the multi-byte markers
        assert_eq!(&d.text[d.at[2]..d.at[3]], "·");
        assert_eq!(&d.text[d.at[6]..], "→ ");
        let d = display("\tcode", 4, true);
        assert_eq!(d.text, "→   code");
        assert_eq!(d.trailing, None);
        // trailing whitespace is found with or without visible markers
        assert_eq!(display("x \t", 4, false).trailing, Some(1));
        assert_eq!(display("   ", 4, false).trailing, Some(0));
        assert_eq!(display("", 4, true).trailing, None);
        // Thai keeps its characters and byte mapping
        let d = display("ก ข", 4, true);
        assert_eq!(d.text, "ก·ข");
        assert_eq!(&d.text[d.at[4]..], "ข");
    }

    #[test]
    fn colour_runs_follow_spans_and_whitespace() {
        let pl = crate::theme::palette(true);
        let mut look = Look::new(pl, FontId::monospace(12.0));
        look.show_ws = false;
        look.tab = 4;
        let src = "let x = 1;";
        let spans = [
            Span {
                start: 0,
                end: 3,
                tok: Tok::Keyword,
            },
            Span {
                start: 8,
                end: 9,
                tok: Tok::Number,
            },
        ];
        let d = display(src, 4, false);
        let r = runs(src, &d, &spans, &look, pl.text);
        let kw = tok_color(Tok::Keyword, true, pl.text);
        let num = tok_color(Tok::Number, true, pl.text);
        assert_eq!(
            r,
            vec![(0..3, kw), (3..8, pl.text), (8..9, num), (9..10, pl.text)]
        );
        // visible whitespace: the markers are faint, the rest keeps its colours
        look.show_ws = true;
        let d = display(src, 4, true);
        let r = runs(src, &d, &spans, &look, pl.text);
        assert_eq!(r[0], (0..3, kw));
        assert_eq!(r[1], (3..5, pl.faint)); // "·" is two bytes
        assert_eq!(&d.text[r[2].0.clone()], "x");
    }
}
