//! Per-chat usage: each turn's tokens and cost go into the chat's totals and the usage ledger
//! (`crate::usage`); limit windows Claude Code reports while it works are remembered for the
//! toolbar chip.

use super::{AgentKind, Task};
use crate::usage::{self, Record, Turn, Window};
use eframe::egui;
use egui::RichText;

impl Task {
    pub(super) fn add_usage(&mut self, u: Turn) {
        self.x.tokens.add(&u.tokens);
        if let Some(c) = u.cost {
            self.cost += c;
        }
        self.record_turn(&u, Some(self.kind));
    }

    /// Put a turn in the ledger (this chat's runs, and reviews by another agent).
    pub(super) fn record_turn(&self, u: &Turn, kind: Option<AgentKind>) {
        let kind = kind.unwrap_or(self.kind);
        let model = if !u.model.is_empty() {
            u.model.clone()
        } else if kind == self.kind {
            self.model.clone()
        } else {
            String::new()
        };
        usage::record(Record {
            at: usage::now(),
            repo: self.repo.display().to_string(),
            agent: kind.name().to_string(),
            model,
            tokens: u.tokens,
            cost: u.cost.unwrap_or(0.0),
        });
    }

    pub(super) fn add_limit(&mut self, w: Window) {
        if self.kind == AgentKind::Claude {
            usage::observe_claude(self.profile.clone(), w);
        }
    }

    /// The chat's tokens and cost (the hover of the header's cost pill; a click there opens
    /// the usage window).
    pub(super) fn usage_tip(&self, ui: &mut egui::Ui) {
        let t = self.x.tokens;
        {
            ui.label(RichText::new("This chat so far").strong());
            egui::Grid::new(("chat_tokens", self.id))
                .num_columns(2)
                .spacing([16.0, 2.0])
                .show(ui, |ui| {
                    for (k, v) in [
                        ("Input", t.input),
                        ("Output", t.output),
                        ("Cache read", t.cache_read),
                        ("Cache write", t.cache_write),
                    ] {
                        ui.label(k);
                        ui.label(usage::short(v));
                        ui.end_row();
                    }
                    if self.cost > 0.0 {
                        ui.label("Cost");
                        ui.label(format!("≈ ${:.2} at API prices", self.cost));
                        ui.end_row();
                    }
                });
            ui.label(
                RichText::new("Click for usage of all agents and plan limits")
                    .small()
                    .weak(),
            );
        }
    }
}
