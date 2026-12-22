//! Chat search from the app's side: the jump bar's "Chats" group follows what's typed
//! (`agents::chatsearch::Search` in `NavUi::chat_search`), a picked hit opens its chat with the
//! find bar on the query — or, for a discarded chat, its transcript window, whose Restore puts
//! the conversation into the project's New chat page.

use super::FoxGitApp;
use crate::agents::chatsearch::{self, Hit, Source, TranscriptOut};
use crate::palette::{Cmd, Item};
use eframe::egui;

/// Where chat hits sit among the jump bar's fuzzy matches (good name matches stay above).
const RANK: i32 = 60;

/// A hit as a jump bar row: who said it · the excerpt (the match marked); the chat and its
/// project on the right.
fn item(h: &Hit, query: &str) -> Item {
    let who = match h.role {
        crate::agents::Role::You => "You: ",
        _ => "",
    };
    let label = format!("{who}{}", h.excerpt);
    let mark = who.len() + h.range.start..who.len() + h.range.end;
    let mut hint = format!(
        "{} · {}",
        crate::agents::first_line(&h.title, 48),
        h.project()
    );
    let cmd = match &h.source {
        Source::Live(id) => Cmd::ChatLine(h.repo.clone(), *id, h.line, query.to_string()),
        Source::Archived(key) => {
            match h
                .at
                .map(|at| crate::shell::model::ago(at as i64, crate::usage::now()))
            {
                Some(a) if a == "just now" => hint.push_str(" · discarded just now"),
                Some(a) => hint.push_str(&format!(" · discarded {a} ago")),
                None => hint.push_str(" · discarded"),
            }
            Cmd::ArchivedChat(key.clone(), h.line, query.to_string())
        }
    };
    Item::new("Chats", label, cmd).hint(hint).found(RANK, mark)
}

impl FoxGitApp {
    /// Before the jump bar draws: its Chats group follows what's typed.
    pub(super) fn chat_search_feed(&mut self, ctx: &egui::Context) {
        if !self.palette.is_open() {
            self.navui.chat_search.reset();
            self.navui.ask_query.clear();
            return;
        }
        let q = self.palette.query().to_string();
        // a sentence typed: ask an agent about it in one of the projects
        if self.navui.ask_query != q {
            self.navui.ask_query = q.clone();
            let t = q.trim();
            let items = if t.chars().count() >= 8 && t.contains(' ') {
                let short = crate::agents::first_line(t, 60);
                self.tabs
                    .iter()
                    .map(|tab| {
                        let label = format!("Ask in {}: {short}", tab.name);
                        let mark = label.len() - short.len()..label.len();
                        Item::new(
                            "Ask an agent",
                            label,
                            Cmd::AskIn(tab.path.clone(), t.to_string()),
                        )
                        .found(40, mark)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            self.palette.replace_group("Ask an agent", items);
        }
        if self.navui.chat_search.update(&self.agents, &q, ctx) {
            let q = q.trim();
            let items = self.navui.chat_search.hits().map(|h| item(h, q)).collect();
            self.palette.replace_group("Chats", items);
        }
    }

    /// A chat hit was picked in the jump bar. False when `cmd` isn't one.
    pub(super) fn open_chat_hit(&mut self, cmd: &Cmd, ctx: &egui::Context) -> bool {
        match cmd {
            Cmd::ChatLine(repo, id, line, q) => {
                self.go_chat(repo, *id, ctx);
                self.agents.find_in_chat(*id, q, Some(*line));
                true
            }
            Cmd::ArchivedChat(key, line, q) => {
                self.navui.chat_search.open_transcript(key, *line, q);
                true
            }
            _ => false,
        }
    }

    /// A discarded chat's transcript window, and what its buttons ask for.
    pub(super) fn chat_search_window(&mut self, ctx: &egui::Context) {
        match chatsearch::transcript_window(ctx, &mut self.navui.chat_search.transcript) {
            Some(TranscriptOut::Restore { repo, text }) => {
                // its project, opened when it isn't (else the current one)
                let there = repo.is_dir();
                self.new_workspace(there.then_some(repo));
                if !self.tabs.is_empty() {
                    self.navui.new_chat.fill(&text);
                    if !there {
                        self.notify(
                            "Its project isn't there any more — the conversation is in this project's New chat".into(),
                            false,
                        );
                    }
                }
            }
            Some(TranscriptOut::Deleted(title)) => {
                self.notify(format!("Deleted “{title}” from the chat history"), true);
            }
            None => {}
        }
    }
}
