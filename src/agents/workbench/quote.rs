//! Add part of something to the message (⌘L, like Cursor / Orca): an agent's answer or a
//! terminal's text opens in a window where you select what you mean; ⌘L or Add to message puts
//! it into the message box — an answer as a Markdown quote, terminal text as a code block — and
//! you type your words after it. (Lines picked in the Changes tab go straight in: see
//! `agent_review::Review::selection_text`.)

use eframe::egui;
use egui::RichText;

/// What's being quoted from.
pub struct Quote {
    pub title: String,
    pub text: String,
    /// Terminal / code text (a code block) rather than prose (a `>` quote).
    pub code: bool,
    /// The selection last frame (char range), what ⌘L adds.
    sel: Option<(usize, usize)>,
}

impl Quote {
    pub fn answer(agent: &str, text: &str) -> Quote {
        Quote {
            title: format!("Quote {agent}'s answer"),
            text: text.to_string(),
            code: false,
            sel: None,
        }
    }

    pub fn terminal(title: &str, text: &str) -> Quote {
        // the screen's trailing blank lines aren't worth showing
        let text = text.trim_end().to_string();
        Quote {
            title: format!("Quote the terminal — {title}"),
            text,
            code: true,
            sel: None,
        }
    }
}

/// The text to put in the message for a selection (`code` = a code block).
pub fn snippet(picked: &str, code: bool, from: &str) -> String {
    let picked = picked.trim_matches('\n');
    if picked.trim().is_empty() {
        return String::new();
    }
    if code {
        format!("From {from}:\n```\n{picked}\n```\n")
    } else {
        let q: Vec<String> = picked
            .lines()
            .map(|l| {
                if l.is_empty() {
                    ">".to_string()
                } else {
                    format!("> {l}")
                }
            })
            .collect();
        format!("{}\n\n", q.join("\n"))
    }
}

/// Append a snippet to a message box's text (a blank line between).
pub fn append(input: &mut String, snippet: &str) {
    if snippet.is_empty() {
        return;
    }
    if !input.trim().is_empty() && !input.ends_with("\n\n") {
        input.push_str(if input.ends_with('\n') { "\n" } else { "\n\n" });
    }
    input.push_str(snippet);
}

/// Draw the window; Some(snippet) = add it to the message. `st` becomes None when it closes.
pub fn window(ctx: &egui::Context, st: &mut Option<Quote>) -> Option<String> {
    let q = st.as_mut()?;
    let screen = ctx.content_rect();
    let w = (screen.width() - 160.0).clamp(360.0, 900.0);
    let h = (screen.height() - 220.0).max(160.0);
    let mut add = false;
    let mut close = false;
    let r = egui::Modal::new(egui::Id::unique("chat_quote")).show(ctx, |ui| {
        let p = crate::theme::pal(ui);
        ui.set_width(w);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&q.title)
                    .size(14.0)
                    .strong()
                    .color(p.text_strong),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::look::button(ui, "x", "", crate::look::Kind::Secondary, true, true)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    close = true;
                }
            });
        });
        ui.label(
            RichText::new(format!(
                "Select what you mean, then {} — or Add to message (nothing selected = all of it).",
                crate::theme::shortcut("L")
            ))
            .size(12.0)
            .color(p.subtext),
        );
        ui.add_space(4.0);
        let mut view = q.text.as_str();
        let out = egui::ScrollArea::vertical()
            .id_salt("chat_quote_scroll")
            .max_height(h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::TextEdit::multiline(&mut view)
                    .id(egui::Id::unique("chat_quote_text"))
                    .font(if q.code {
                        egui::FontId::monospace(12.5)
                    } else {
                        egui::FontId::proportional(13.5)
                    })
                    .desired_width(f32::INFINITY)
                    .show(ui)
            })
            .inner;
        if let Some(c) = out.cursor_range {
            let r = c.as_sorted_char_range();
            q.sel = (r.end.0 > r.start.0).then_some((r.start.0, r.end.0));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = if q.sel.is_some() {
                format!("Add selection to message  {}", crate::theme::shortcut("L"))
            } else {
                format!("Add all to message  {}", crate::theme::shortcut("L"))
            };
            if crate::look::button(ui, "plus", &label, crate::look::Kind::Primary, true, true)
                .clicked()
            {
                add = true;
            }
        });
    });
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L)) {
        add = true;
    }
    let mut snip = None;
    if add {
        let picked: String = match q.sel {
            Some((a, b)) => q.text.chars().skip(a).take(b - a).collect(),
            None => q.text.clone(),
        };
        let from = if q.code { "the terminal" } else { "the answer" };
        snip = Some(snippet(&picked, q.code, from));
        close = true;
    }
    if close || r.should_close() {
        *st = None;
    }
    snip.filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_code_blocks() {
        assert_eq!(
            snippet("a line\n\nnext", false, "x"),
            "> a line\n>\n> next\n\n"
        );
        assert_eq!(
            snippet("\nerror[E0308]: mismatched types\n", true, "the terminal"),
            "From the terminal:\n```\nerror[E0308]: mismatched types\n```\n"
        );
        assert_eq!(snippet("  \n", false, "x"), "");
        let mut input = String::from("Look at this");
        append(&mut input, "> quoted\n\n");
        assert_eq!(input, "Look at this\n\n> quoted\n\n");
        let mut empty = String::new();
        append(&mut empty, "> q\n\n");
        assert_eq!(empty, "> q\n\n");
    }
}
