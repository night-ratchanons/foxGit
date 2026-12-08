//! The Compare / Browse windows and file-at-a-commit requests (restore, history at a commit),
//! wired into the app: they may belong to a repository that isn't the active tab.

use super::{FoxGitApp, JobKind, View};
use crate::compare::Open;
use crate::restore::{Out, Req};
use eframe::egui;

impl FoxGitApp {
    /// `Action::CompareBrowse` from a view of the active tab.
    pub(super) fn open_browse_compare(&mut self, req: Open) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        match req {
            Open::Compare { a, b } => self.cb.open_compare(tab, a, b),
            Open::Browse { rev, path } => {
                let repo = tab.path.clone();
                self.cb.open_browse(&repo, rev, path.as_deref());
            }
        }
    }

    /// Draw the windows, then do what they (and the file-history windows) asked for.
    pub(super) fn browse_compare_windows(&mut self, ctx: &egui::Context) {
        let mut out = self.cb.ui(ctx);
        for f in &mut self.file_hist {
            out.append(&mut f.out);
        }
        for o in out {
            match o {
                Out::File(_, Req::Notify(text, ok)) => self.notify(text, ok),
                Out::File(
                    repo,
                    Req::Restore {
                        op,
                        path,
                        from,
                        dirty,
                    },
                ) => {
                    let Some(i) = self.tabs.iter().position(|t| t.path == repo) else {
                        self.notify(
                            "Open the project in a tab to restore files into it".into(),
                            false,
                        );
                        continue;
                    };
                    if dirty {
                        // the confirmation runs its op in the active tab: show that project
                        self.select_tab(i);
                        self.dialog = Some(crate::restore::confirm_dialog(op, &path, &from));
                    } else {
                        let id = self.tabs[i].id;
                        self.enqueue(Some(id), repo, JobKind::Op(op));
                    }
                }
                Out::History {
                    repo,
                    path,
                    blame,
                    rev,
                } => {
                    self.file_hist
                        .retain(|f| !(f.repo == repo && f.is_for_at(&path, rev)));
                    self.file_hist.push(crate::filehist::FileHistory::open_at(
                        &repo, &path, blame, rev, ctx,
                    ));
                }
                Out::Browse { repo, rev } => self.cb.open_browse(&repo, rev, None),
                Out::ShowCommit { repo, oid } => {
                    if let Some(i) = self.tabs.iter().position(|t| t.path == repo) {
                        self.select_tab(i);
                        let t = &mut self.tabs[i];
                        t.view = View::History;
                        if !t.search.is_empty() {
                            t.search.clear();
                            t.apply_filter();
                        }
                        t.select_commit(oid);
                        t.scroll_to_selected = true;
                    }
                }
            }
        }
    }

    /// Dev only (`FOXGIT_DEMO`): `compare:<a>...<b>` (since they split) / `compare:<a>..<b>`
    /// (directly), `comparecommits:<a>...<b>`, `browse:<rev>[:<path>]`, `restoreconfirm:<path>`
    /// (the "overwrite your changes?" dialog), `picks` (two commits ⌘-clicked in History),
    /// `histat:<rev>:<path>` / `blameat:<rev>:<path>` (file history / blame as of a commit).
    #[cfg(debug_assertions)]
    pub(super) fn browse_compare_demo(&mut self, k: &str, arg: &str, ctx: &egui::Context) {
        let i = self.active;
        match k {
            "compare" | "comparecommits" => {
                let (a, b, mode) = match arg.split_once("...") {
                    Some((a, b)) => (a, b, crate::compare::Mode::SinceSplit),
                    None => match arg.split_once("..") {
                        Some((a, b)) => (a, b, crate::compare::Mode::Direct),
                        None => (arg, "", crate::compare::Mode::SinceSplit),
                    },
                };
                let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
                self.cb.open_compare(&self.tabs[i], some(a), some(b));
                if let Some(c) = self.cb.compares.last_mut() {
                    c.set_mode(mode);
                    c.show_commits(k == "comparecommits");
                }
            }
            "browse" => {
                let (rev, path) = match arg.split_once(':') {
                    Some((r, p)) => (r, Some(p)),
                    None => (arg, None),
                };
                let repo = self.tabs[i].path.clone();
                let oid = crate::compare::resolve(&self.tabs[i].repo.repo, rev);
                if let Ok(oid) = oid {
                    self.cb.open_browse(&repo, oid, path);
                }
            }
            "histat" | "blameat" => {
                let Some((rev, path)) = arg.split_once(':') else {
                    return;
                };
                if let Ok(oid) = crate::compare::resolve(&self.tabs[i].repo.repo, rev) {
                    let repo = self.tabs[i].path.clone();
                    self.file_hist.push(crate::filehist::FileHistory::open_at(
                        &repo,
                        path,
                        k == "blameat",
                        Some(oid),
                        ctx,
                    ));
                }
            }
            "restoreconfirm" => {
                let Some(head) = self.tabs[i].refs.head_oid else {
                    return;
                };
                let from = head.to_string()[..7].to_string();
                let op = crate::git::Op::RestoreFile {
                    source: head.to_string(),
                    path: arg.to_string(),
                };
                self.dialog = Some(crate::restore::confirm_dialog(op, arg, &from));
            }
            "picks" => {
                // (history may still be loading: find them with libgit2)
                let t = &mut self.tabs[i];
                t.view = View::History;
                let a = crate::compare::resolve(&t.repo.repo, "HEAD~3");
                let b = crate::compare::resolve(&t.repo.repo, "HEAD~1");
                if let (Ok(a), Ok(b)) = (a, b) {
                    t.select_commit(a);
                    t.commit_sel = vec![a, b];
                    t.select_commit(b);
                }
            }
            _ => {}
        }
    }
}
