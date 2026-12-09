//! Split panes of an agent chat — retired. The chat page is a workbench now (`workbench.rs`):
//! the conversation with Changes / Files / Steps / Info and the terminals beside it in the
//! inspector, which is what splitting a chat into panes was for.
//!
//! What's left is the saved shape, so chats saved by versions that could split (their
//! `SavedTask::panes`) still load and are saved back unchanged.

use super::Pane;

/// How a chat was split (saved with the chat; no longer drawn).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Panes side by side; 1 = not split.
    pub n: usize,
    /// What each pane showed, left to right.
    pub kinds: Vec<Pane>,
    /// Width shares of two and of three panes.
    pub r2: Vec<f32>,
    pub r3: Vec<f32>,
    /// Panes before the last unsplit.
    pub last: usize,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            n: 1,
            kinds: Vec::new(),
            r2: Vec::new(),
            r3: Vec::new(),
            last: 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_saved_by_older_versions_still_load_and_round_trip() {
        let old = r#"{"n":2,"kinds":["Chat","Changes"],"r2":[0.6,0.4],"r3":[],"last":3}"#;
        let l: Layout = serde_json::from_str(old).unwrap();
        assert_eq!((l.n, l.last), (2, 3));
        assert_eq!(l.kinds, [Pane::Chat, Pane::Changes]);
        let back: Layout = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        let empty: Layout = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Layout::default());
    }
}
