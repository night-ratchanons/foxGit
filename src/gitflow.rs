//! Git Flow without the git-flow binary: Initialize (branch names and prefixes in git config
//! `gitflow.branch.*` / `gitflow.prefix.*`, like git-flow AVH, so repositories set up by it are
//! recognized), Start feature / release / hotfix, and Finish — planned as a list of ordinary git
//! commands from the repository's state, so the confirmation shows exactly what runs. A finish
//! that stops on a merge conflict is picked up again by planning once more: steps already done
//! (merged, tagged, deleted) are left out.

use crate::app::{Action, RepoTab};
use crate::branchops::{self, BranchOp};
use crate::branchui::{buttons, commands_box, hint, modal, After, Open, Out};
use crate::git::Op;
use crate::theme;
use eframe::egui;
use egui::RichText;
use git2::{BranchType, Repository};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Feature,
    Release,
    Hotfix,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Feature, Kind::Release, Kind::Hotfix];

    pub fn noun(self) -> &'static str {
        match self {
            Kind::Feature => "feature",
            Kind::Release => "release",
            Kind::Hotfix => "hotfix",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Feature => "Feature",
            Kind::Release => "Release",
            Kind::Hotfix => "Hotfix",
        }
    }
}

/// Branch names and prefixes (git-flow AVH's config keys).
#[derive(Clone, Debug, PartialEq)]
pub struct FlowCfg {
    /// Production branch (`gitflow.branch.master`).
    pub master: String,
    pub develop: String,
    pub feature: String,
    pub release: String,
    pub hotfix: String,
    pub support: String,
    /// `gitflow.prefix.versiontag`, e.g. "v".
    pub tag_prefix: String,
}

impl FlowCfg {
    /// Suggested names for this repository's branches.
    pub fn defaults(locals: &[&str]) -> Self {
        let master = ["main", "master", "trunk"]
            .into_iter()
            .find(|b| locals.contains(b))
            .unwrap_or("main");
        FlowCfg {
            master: master.into(),
            develop: if locals.contains(&"dev") && !locals.contains(&"develop") {
                "dev".into()
            } else {
                "develop".into()
            },
            feature: "feature/".into(),
            release: "release/".into(),
            hotfix: "hotfix/".into(),
            support: "support/".into(),
            tag_prefix: String::new(),
        }
    }

    pub fn prefix(&self, k: Kind) -> &str {
        match k {
            Kind::Feature => &self.feature,
            Kind::Release => &self.release,
            Kind::Hotfix => &self.hotfix,
        }
    }

    /// The kind and short name of a flow branch (`feature/login` → Feature, "login").
    pub fn kind_of<'a>(&self, branch: &'a str) -> Option<(Kind, &'a str)> {
        Kind::ALL.into_iter().find_map(|k| {
            let p = self.prefix(k);
            branch
                .strip_prefix(p)
                .filter(|n| !p.is_empty() && !n.is_empty())
                .map(|n| (k, n))
        })
    }

    /// Where a new branch of this kind starts by default.
    pub fn base_of(&self, k: Kind) -> &str {
        match k {
            Kind::Hotfix => &self.master,
            _ => &self.develop,
        }
    }
}

/// The repository's Git Flow settings, when it has been initialized.
pub fn read(repo: &Repository) -> Option<FlowCfg> {
    let cfg = repo.config().ok()?.snapshot().ok()?;
    let get = |k: &str| cfg.get_string(k).ok();
    let master = get("gitflow.branch.master")?;
    let develop = get("gitflow.branch.develop")?;
    let d = FlowCfg::defaults(&[]);
    Some(FlowCfg {
        master,
        develop,
        feature: get("gitflow.prefix.feature").unwrap_or(d.feature),
        release: get("gitflow.prefix.release").unwrap_or(d.release),
        hotfix: get("gitflow.prefix.hotfix").unwrap_or(d.hotfix),
        support: get("gitflow.prefix.support").unwrap_or(d.support),
        tag_prefix: get("gitflow.prefix.versiontag").unwrap_or_default(),
    })
}

fn v(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

/// Initialize: store the names, create the development branch from production if missing.
pub fn init_steps(cfg: &FlowCfg, has_develop: bool) -> Vec<Vec<String>> {
    let mut out = vec![
        v(&["config", "gitflow.branch.master", &cfg.master]),
        v(&["config", "gitflow.branch.develop", &cfg.develop]),
        v(&["config", "gitflow.prefix.feature", &cfg.feature]),
        v(&["config", "gitflow.prefix.release", &cfg.release]),
        v(&["config", "gitflow.prefix.hotfix", &cfg.hotfix]),
        v(&["config", "gitflow.prefix.support", &cfg.support]),
        v(&["config", "gitflow.prefix.versiontag", &cfg.tag_prefix]),
    ];
    if !has_develop {
        out.push(v(&["branch", &cfg.develop, &cfg.master]));
    }
    out
}

/// Start: a new branch from `base`, switched to; its base is remembered (AVH does the same).
pub fn start_steps(cfg: &FlowCfg, kind: Kind, name: &str, base: &str) -> Vec<Vec<String>> {
    let branch = format!("{}{name}", cfg.prefix(kind));
    vec![
        v(&["checkout", "-b", &branch, base]),
        v(&["config", &format!("gitflow.branch.{branch}.base"), base]),
    ]
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct FinishOpts {
    /// Keep the branch afterwards.
    pub keep: bool,
    /// Push the branches (and the tag) to this remote afterwards.
    pub push: Option<String>,
    /// Feature only: one squashed commit instead of a merge commit.
    pub squash: bool,
    /// Release / hotfix: tag the production branch.
    pub tag: bool,
    pub tag_message: String,
}

/// What's already done for a finish (read with [`state`]).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    pub current: Option<String>,
    pub branch_exists: bool,
    /// The production branch already has the branch's changes (release / hotfix).
    pub merged_master: bool,
    /// The development branch (or a feature's base) already has them.
    pub merged_develop: bool,
    pub tag_exists: bool,
    /// The branch exists on the push remote (deleted there too unless kept).
    pub on_remote: bool,
    /// `gitflow.branch.<branch>.base` (where a feature goes back to).
    pub base: Option<String>,
}

/// The version tag a release / hotfix gets.
pub fn tag_name(cfg: &FlowCfg, name: &str) -> String {
    format!("{}{name}", cfg.tag_prefix)
}

fn merge_message(branch: &str, into: &str, cfg: &FlowCfg) -> String {
    if into == cfg.master {
        format!("Merge branch '{branch}'")
    } else {
        format!("Merge branch '{branch}' into {into}")
    }
}

/// The commands that finish `branch`, given what's already done.
pub fn finish_steps(
    cfg: &FlowCfg,
    kind: Kind,
    branch: &str,
    opts: &FinishOpts,
    st: &State,
) -> Vec<Vec<String>> {
    let name = branch.strip_prefix(cfg.prefix(kind)).unwrap_or(branch);
    let mut out = Vec::new();
    let mut cur = st.current.clone();
    let checkout = |out: &mut Vec<Vec<String>>, cur: &mut Option<String>, b: &str| {
        if cur.as_deref() != Some(b) {
            out.push(v(&["checkout", b]));
            *cur = Some(b.to_string());
        }
    };
    // a feature goes back to where it started (develop unless told otherwise)
    let back = match kind {
        Kind::Feature => st.base.clone().unwrap_or_else(|| cfg.develop.clone()),
        _ => cfg.develop.clone(),
    };
    let squash = opts.squash && kind == Kind::Feature;
    let tag = tag_name(cfg, name);
    let tagging = opts.tag && kind != Kind::Feature;
    if st.branch_exists {
        if kind != Kind::Feature && !st.merged_master {
            checkout(&mut out, &mut cur, &cfg.master);
            out.push(v(&[
                "merge",
                "--no-ff",
                "-m",
                &merge_message(branch, &cfg.master, cfg),
                branch,
            ]));
        }
        if tagging && !st.tag_exists {
            let msg = if opts.tag_message.trim().is_empty() {
                format!("{} {name}", kind.title())
            } else {
                opts.tag_message.trim().to_string()
            };
            out.push(v(&["tag", "-a", &tag, "-m", &msg, &cfg.master]));
        }
        if !st.merged_develop {
            checkout(&mut out, &mut cur, &back);
            if squash {
                out.push(v(&["merge", "--squash", branch]));
                out.push(v(&[
                    "commit",
                    "-m",
                    &format!("{} (squashed)", merge_message(branch, &back, cfg)),
                ]));
            } else {
                out.push(v(&[
                    "merge",
                    "--no-ff",
                    "-m",
                    &merge_message(branch, &back, cfg),
                    branch,
                ]));
            }
        }
        if !opts.keep {
            if cur.as_deref() == Some(branch) {
                checkout(&mut out, &mut cur, &back);
            }
            // -d checks it's merged; a squash isn't a merge to git
            out.push(v(&["branch", if squash { "-D" } else { "-d" }, branch]));
        }
    } else if tagging && !st.tag_exists {
        // resumed after the branch is gone: only the tag is left
        out.push(v(&[
            "tag",
            "-a",
            &tag,
            "-m",
            &format!("{} {name}", kind.title()),
            &cfg.master,
        ]));
    }
    if let Some(r) = &opts.push {
        let mut push = v(&["push", r, &back]);
        if kind != Kind::Feature {
            push.push(cfg.master.clone());
            if tagging {
                push.push(format!("refs/tags/{tag}"));
            }
        }
        out.push(push);
        if !opts.keep && st.on_remote {
            out.push(v(&["push", r, "--delete", branch]));
        }
    }
    out
}

/// `into` already has `branch`'s changes: an ancestor of it, or merging would change nothing
/// (a squash merged it). A branch that's gone counts as merged.
pub fn merged(repo: &Repository, into: &str, branch: &str) -> bool {
    let tip = |b: &str| {
        repo.find_branch(b, BranchType::Local)
            .ok()
            .and_then(|r| r.get().peel_to_commit().ok())
    };
    let (Some(i), Some(b)) = (tip(into), tip(branch)) else {
        return tip(branch).is_none();
    };
    if i.id() == b.id() || repo.graph_descendant_of(i.id(), b.id()).unwrap_or(false) {
        return true;
    }
    let Ok(index) = repo.merge_commits(&i, &b, None) else {
        return false;
    };
    !index.has_conflicts()
        && i.tree().ok().is_some_and(|t| {
            repo.diff_tree_to_index(Some(&t), Some(&index), None)
                .map(|d| d.deltas().len() == 0)
                .unwrap_or(false)
        })
}

/// Read what's already done for finishing `branch`.
pub fn state(
    repo: &Repository,
    cfg: &FlowCfg,
    kind: Kind,
    branch: &str,
    push: Option<&str>,
) -> State {
    let name = branch.strip_prefix(cfg.prefix(kind)).unwrap_or(branch);
    let base = repo
        .config()
        .ok()
        .and_then(|mut c| c.snapshot().ok())
        .and_then(|c| c.get_string(&format!("gitflow.branch.{branch}.base")).ok())
        .filter(|b| repo.find_branch(b, BranchType::Local).is_ok());
    let back = match kind {
        Kind::Feature => base.clone().unwrap_or_else(|| cfg.develop.clone()),
        _ => cfg.develop.clone(),
    };
    State {
        current: repo
            .head()
            .ok()
            .filter(|h| h.is_branch())
            .and_then(|h| h.shorthand().ok().map(String::from)),
        branch_exists: repo.find_branch(branch, BranchType::Local).is_ok(),
        merged_master: kind != Kind::Feature && merged(repo, &cfg.master, branch),
        merged_develop: merged(repo, &back, branch),
        tag_exists: repo
            .find_reference(&format!("refs/tags/{}", tag_name(cfg, name)))
            .is_ok(),
        on_remote: push.is_some_and(|r| {
            repo.find_reference(&format!("refs/remotes/{r}/{branch}"))
                .is_ok()
        }),
        base,
    }
}

// --------------------------------------------------------------------------- app state

/// A finish that stopped (conflict …), to continue.
#[derive(Clone, Debug, PartialEq)]
pub struct Paused {
    pub repo: PathBuf,
    pub kind: Kind,
    pub branch: String,
    pub opts: FinishOpts,
}

/// Flow settings per repository (re-read every few seconds / after jobs) and paused finishes.
#[derive(Default)]
pub struct Flow {
    cfg: HashMap<PathBuf, (Instant, Option<FlowCfg>)>,
    pub paused: Vec<Paused>,
}

impl Flow {
    pub fn cfg(&mut self, repo: &Path) -> Option<FlowCfg> {
        let fresh = self
            .cfg
            .get(repo)
            .is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(5));
        if !fresh {
            let c = Repository::open(repo).ok().and_then(|r| read(&r));
            self.cfg.insert(repo.to_path_buf(), (Instant::now(), c));
        }
        self.cfg.get(repo).and_then(|(_, c)| c.clone())
    }

    pub fn invalidate(&mut self) {
        self.cfg.clear();
    }

    pub fn paused_in(&self, repo: &Path) -> Option<&Paused> {
        self.paused.iter().find(|p| p.repo == repo)
    }

    pub fn set_paused(&mut self, p: Option<Paused>, repo: &Path) {
        self.paused.retain(|x| x.repo != repo);
        self.paused.extend(p);
    }
}

/// Where the app leaves the active tab's paused finish for [`paused_banner`].
pub fn paused_id() -> egui::Id {
    egui::Id::unique("bw_flow_paused")
}

/// "Git Flow: finishing release/1.2 stopped …" with Continue / Forget.
pub fn paused_banner(ui: &mut egui::Ui, tab: &RepoTab, actions: &mut Vec<Action>) {
    let Some(p) = ui
        .ctx()
        .data(|d| d.get_temp::<Option<Paused>>(paused_id()))
        .flatten()
        .filter(|p| p.repo == tab.path)
    else {
        return;
    };
    let pal = theme::pal(ui);
    let in_progress = tab.repo.repo.state() != git2::RepositoryState::Clean;
    let conflicts = !tab.conflicted().is_empty();
    egui::Frame::new()
        .fill(theme::alpha(pal.purple, 0.12))
        .stroke(egui::Stroke::new(1.0, theme::alpha(pal.purple, 0.35)))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .corner_radius(8.0)
        .show(ui, |ui| {
            let text = if conflicts || in_progress {
                format!(
                    "Git Flow: finishing {} stopped at a merge. Resolve it and Continue merge \
                     (above), then Continue finish — the steps already done are skipped.",
                    p.branch
                )
            } else {
                format!(
                    "Git Flow: finishing {} stopped — see the Git console for why. Fix it, then \
                     Continue finish; the steps already done are skipped.",
                    p.branch
                )
            };
            ui.add(egui::Label::new(RichText::new(text).color(pal.purple)).wrap());
            ui.horizontal(|ui| {
                let go = ui.add_enabled(
                    !in_progress,
                    egui::Button::new(
                        RichText::new("Continue finish…")
                            .strong()
                            .color(pal.on_accent),
                    )
                    .fill(pal.purple)
                    .stroke(egui::Stroke::NONE),
                );
                if go
                    .on_disabled_hover_text("Finish the merge in progress first")
                    .clicked()
                {
                    actions.push(Action::Branch(Open::Flow(Req::Continue)));
                }
                if ui
                    .button("Forget")
                    .on_hover_text("Stop offering to continue (nothing is undone)")
                    .clicked()
                {
                    actions.push(Action::Branch(Open::Flow(Req::Forget)));
                }
            });
        });
    ui.add_space(6.0);
}

// --------------------------------------------------------------------------- dialogs

#[derive(Clone, Debug)]
pub enum Req {
    Init,
    Start(Kind),
    /// Finish this branch (None = the current one, or pick).
    Finish(Option<String>),
    Continue,
    Forget,
}

pub enum Dlg {
    Init {
        cfg: FlowCfg,
        has_develop: bool,
        again: bool,
    },
    Start {
        cfg: FlowCfg,
        kind: Kind,
        name: String,
        base: String,
    },
    Finish {
        cfg: FlowCfg,
        branch: String,
        opts: FinishOpts,
        push_on: bool,
        remote: Option<String>,
        /// State of `branch` (re-read when the pick changes).
        st: (String, State),
    },
}

fn finish_dlg(cfg: FlowCfg, tab: &RepoTab, branch: String, opts: Option<FinishOpts>) -> Dlg {
    let remote = crate::branchui::default_remote(tab);
    let kind = cfg.kind_of(&branch).map(|k| k.0).unwrap_or(Kind::Feature);
    let opts = opts.unwrap_or_else(|| FinishOpts {
        tag: kind != Kind::Feature,
        ..Default::default()
    });
    let push_on = opts.push.is_some();
    let st = state(&tab.repo.repo, &cfg, kind, &branch, remote.as_deref());
    Dlg::Finish {
        st: (branch.clone(), st),
        cfg,
        branch,
        opts,
        push_on,
        remote,
    }
}

/// Open a request (the flow settings, the paused finish of this repo).
pub fn open(r: Req, tab: &RepoTab, flow: &mut Flow) -> (Option<Dlg>, Vec<Out>) {
    let note = |t: &str| vec![Out::Act(Action::Notify(t.to_string(), false))];
    let cfg = flow.cfg(&tab.path);
    let locals: Vec<&str> = tab.refs.locals.iter().map(|b| b.name.as_str()).collect();
    match r {
        Req::Init => {
            if tab.repo.is_head_unborn() {
                return (None, note("Make a first commit before setting up Git Flow"));
            }
            let again = cfg.is_some();
            let cfg = cfg.unwrap_or_else(|| FlowCfg::defaults(&locals));
            (
                Some(Dlg::Init {
                    has_develop: locals.contains(&cfg.develop.as_str()),
                    cfg,
                    again,
                }),
                Vec::new(),
            )
        }
        Req::Start(kind) => match cfg {
            Some(cfg) => (
                Some(Dlg::Start {
                    base: cfg.base_of(kind).to_string(),
                    cfg,
                    kind,
                    name: String::new(),
                }),
                Vec::new(),
            ),
            None => (
                None,
                note("Initialize Git Flow first (Repository → Git Flow)"),
            ),
        },
        Req::Finish(branch) => {
            let Some(cfg) = cfg else {
                return (
                    None,
                    note("Initialize Git Flow first (Repository → Git Flow)"),
                );
            };
            let current = tab
                .refs
                .head_name
                .clone()
                .filter(|_| !tab.refs.head_detached);
            let pick = branch
                .or_else(|| current.filter(|c| cfg.kind_of(c).is_some()))
                .or_else(|| {
                    locals
                        .iter()
                        .find(|b| cfg.kind_of(b).is_some())
                        .map(|b| b.to_string())
                });
            match pick {
                Some(b) => (Some(finish_dlg(cfg, tab, b, None)), Vec::new()),
                None => (None, note("No feature, release or hotfix branch to finish")),
            }
        }
        Req::Continue => {
            let Some(p) = flow.paused_in(&tab.path).cloned() else {
                return (None, Vec::new());
            };
            match cfg {
                Some(cfg) => (
                    Some(finish_dlg(cfg, tab, p.branch, Some(p.opts))),
                    Vec::new(),
                ),
                None => (None, Vec::new()),
            }
        }
        Req::Forget => {
            flow.set_paused(None, &tab.path);
            (None, Vec::new())
        }
    }
}

fn flow_op(title: String, steps: Vec<Vec<String>>) -> Op {
    Op::Branch(BranchOp::Flow { title, steps })
}

fn commands(steps: &[Vec<String>]) -> Vec<String> {
    steps.iter().map(|s| branchops::command_line(s)).collect()
}

fn text_row(ui: &mut egui::Ui, label: &str, value: &mut String, hint_text: &str) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint_text)
            .desired_width(260.0),
    );
    ui.end_row();
}

/// One dialog; returns whether it stays open.
pub fn dialog(ctx: &egui::Context, d: &mut Dlg, tab: &RepoTab, out: &mut Vec<Out>) -> bool {
    let locals: Vec<&str> = tab.refs.locals.iter().map(|b| b.name.as_str()).collect();
    match d {
        Dlg::Init {
            cfg,
            has_develop,
            again,
        } => modal(
            ctx,
            "flow_init",
            if *again {
                "Git Flow settings"
            } else {
                "Initialize Git Flow"
            },
            480.0,
            |ui| {
                let p = theme::pal(ui);
                hint(
                    ui,
                    "Stored in this repository's git config like git-flow (AVH) does, so the command-line tool and other apps agree.",
                    p.subtext,
                );
                ui.add_space(6.0);
                egui::Grid::new("flow_init_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Production branch:");
                        egui::ComboBox::from_id_salt("flow_master")
                            .selected_text(cfg.master.as_str())
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                for b in &locals {
                                    ui.selectable_value(&mut cfg.master, b.to_string(), *b);
                                }
                            });
                        ui.end_row();
                        text_row(ui, "Development branch:", &mut cfg.develop, "develop");
                        text_row(ui, "Feature prefix:", &mut cfg.feature, "feature/");
                        text_row(ui, "Release prefix:", &mut cfg.release, "release/");
                        text_row(ui, "Hotfix prefix:", &mut cfg.hotfix, "hotfix/");
                        text_row(ui, "Support prefix:", &mut cfg.support, "support/");
                        text_row(ui, "Version tag prefix:", &mut cfg.tag_prefix, "e.g. v");
                    });
                *has_develop = locals.contains(&cfg.develop.trim());
                let develop_bad = cfg.develop.trim() == cfg.master
                    || branchops::name_problem(cfg.develop.trim(), "branch", &[]).is_some();
                let prefix_bad = [&cfg.feature, &cfg.release, &cfg.hotfix, &cfg.support]
                    .iter()
                    .any(|x| x.trim().is_empty() || x.contains(char::is_whitespace));
                let master_ok = locals.contains(&cfg.master.as_str());
                if !*has_develop && !develop_bad {
                    hint(
                        ui,
                        &format!("{} is created from {}.", cfg.develop.trim(), cfg.master),
                        p.green,
                    );
                }
                if develop_bad {
                    hint(
                        ui,
                        "Pick a different, valid development branch name.",
                        p.red,
                    );
                }
                if prefix_bad {
                    hint(ui, "Prefixes can't be empty or contain spaces.", p.red);
                }
                let mut c = cfg.clone();
                c.develop = c.develop.trim().to_string();
                let steps = init_steps(&c, *has_develop);
                ui.add_space(4.0);
                commands_box(ui, &commands(&steps));
                let (ok, cancel) = buttons(
                    ui,
                    if *again { "Save" } else { "Initialize" },
                    master_ok && !develop_bad && !prefix_bad,
                    false,
                );
                if ok {
                    out.push(Out::Then(
                        flow_op("Initialize Git Flow".into(), steps),
                        After::Flow,
                    ));
                }
                !(ok || cancel)
            },
        ),
        Dlg::Start {
            cfg,
            kind,
            name,
            base,
        } => modal(
            ctx,
            "flow_start",
            &format!("Start {}", kind.noun()),
            460.0,
            |ui| {
                let p = theme::pal(ui);
                ui.label(match kind {
                    Kind::Feature => "Feature name:",
                    _ => "Version:",
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(cfg.prefix(*kind))
                            .monospace()
                            .color(p.subtext),
                    );
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(match kind {
                                Kind::Feature => "login-page",
                                _ => "1.2.0",
                            })
                            .desired_width(f32::INFINITY),
                    )
                    .request_focus();
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Start from:");
                    egui::ComboBox::from_id_salt("flow_base")
                        .selected_text(base.as_str())
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for b in [cfg.develop.clone(), cfg.master.clone()] {
                                ui.selectable_value(base, b.clone(), b);
                            }
                            ui.separator();
                            for b in &locals {
                                if *b != cfg.develop && *b != cfg.master {
                                    ui.selectable_value(base, b.to_string(), *b);
                                }
                            }
                        });
                });
                let branch = format!("{}{}", cfg.prefix(*kind), name.trim());
                let problem = if name.trim().is_empty() {
                    Some(String::new())
                } else {
                    branchops::name_problem(&branch, "branch", &locals)
                };
                let base_ok = locals.contains(&base.as_str());
                if let Some(pr) = problem.as_ref().filter(|p| !p.is_empty()) {
                    hint(ui, pr, p.red);
                } else if !base_ok {
                    hint(ui, &format!("{base} doesn't exist here"), p.red);
                }
                if *kind != Kind::Feature && problem.is_none() {
                    hint(
                        ui,
                        &format!(
                            "Finishing it merges into {} and {}, tagged {}.",
                            cfg.master,
                            cfg.develop,
                            tag_name(cfg, name.trim())
                        ),
                        p.subtext,
                    );
                }
                let steps = start_steps(cfg, *kind, name.trim(), base);
                if problem.is_none() {
                    ui.add_space(4.0);
                    commands_box(ui, &commands(&steps));
                }
                let (ok, cancel) = buttons(
                    ui,
                    &format!("Start {}", kind.noun()),
                    problem.is_none() && base_ok,
                    false,
                );
                if ok {
                    out.push(Out::Then(
                        flow_op(format!("Start {branch}"), steps),
                        After::Flow,
                    ));
                }
                !(ok || cancel)
            },
        ),
        Dlg::Finish {
            cfg,
            branch,
            opts,
            push_on,
            remote,
            st,
        } => {
            let kind = cfg.kind_of(branch).map(|k| k.0).unwrap_or(Kind::Feature);
            modal(
                ctx,
                "flow_finish",
                &format!("Finish {branch}"),
                520.0,
                |ui| {
                    let p = theme::pal(ui);
                    let flow_branches: Vec<&str> = locals
                        .iter()
                        .copied()
                        .filter(|b| cfg.kind_of(b).is_some())
                        .collect();
                    if flow_branches.len() > 1 || !flow_branches.contains(&branch.as_str()) {
                        ui.horizontal(|ui| {
                            ui.label("Branch:");
                            egui::ComboBox::from_id_salt("flow_finish_branch")
                                .selected_text(branch.as_str())
                                .width(300.0)
                                .show_ui(ui, |ui| {
                                    for b in &flow_branches {
                                        ui.selectable_value(branch, b.to_string(), *b);
                                    }
                                });
                        });
                        ui.add_space(4.0);
                    }
                    let what = match kind {
                        Kind::Feature => format!(
                            "Merges it into {} (--no-ff), then deletes it.",
                            st.1.base.as_deref().unwrap_or(&cfg.develop)
                        ),
                        _ => format!(
                            "Merges it into {}, tags it, merges it back into {}, then deletes it.",
                            cfg.master, cfg.develop
                        ),
                    };
                    hint(ui, &what, p.subtext);
                    ui.add_space(6.0);
                    if kind != Kind::Feature {
                        ui.checkbox(
                            &mut opts.tag,
                            format!(
                                "Tag {}",
                                tag_name(cfg, cfg.kind_of(branch).map(|k| k.1).unwrap_or(""))
                            ),
                        );
                        if opts.tag {
                            ui.add(
                                egui::TextEdit::singleline(&mut opts.tag_message)
                                    .hint_text(format!(
                                        "Tag message (default: {} {})",
                                        kind.title(),
                                        cfg.kind_of(branch).map(|k| k.1).unwrap_or("")
                                    ))
                                    .desired_width(f32::INFINITY),
                            );
                        }
                    } else {
                        ui.checkbox(&mut opts.squash, "Squash into one commit");
                    }
                    ui.checkbox(&mut opts.keep, "Keep the branch");
                    match remote {
                        Some(r) => {
                            ui.checkbox(push_on, format!("Push to {r} afterwards"));
                        }
                        None => {
                            ui.add_enabled(false, egui::Checkbox::new(push_on, "Push afterwards"))
                                .on_disabled_hover_text("No remote");
                        }
                    }
                    opts.push = remote.clone().filter(|_| *push_on);
                    // the state belongs to the picked branch and push remote
                    if st.0 != *branch {
                        *st = (
                            branch.clone(),
                            state(&tab.repo.repo, cfg, kind, branch, opts.push.as_deref()),
                        );
                    }
                    let mut s = st.1.clone();
                    s.on_remote = opts.push.as_deref().is_some_and(|r| {
                        tab.refs
                            .remotes
                            .iter()
                            .any(|x| x.remote == r && x.branch == *branch)
                    });
                    let steps = finish_steps(cfg, kind, branch, opts, &s);
                    let dirty = !tab.status.is_clean();
                    let busy = tab.repo.repo.state() != git2::RepositoryState::Clean;
                    if dirty {
                        hint(
                            ui,
                            "⚠ Commit or stash your changes first — finishing switches branches.",
                            p.orange,
                        );
                    }
                    if busy {
                        hint(
                            ui,
                            "⚠ A merge or rebase is in progress — finish it first.",
                            p.orange,
                        );
                    }
                    if steps.is_empty() {
                        hint(ui, "✔ Nothing left to do — it's finished.", p.green);
                    } else {
                        ui.add_space(4.0);
                        commands_box(ui, &commands(&steps));
                        hint(
                        ui,
                        "If a merge stops on a conflict, resolve it, Continue merge, then Continue finish.",
                        p.faint,
                    );
                    }
                    let (ok, cancel) = buttons(
                        ui,
                        &format!("Finish {}", kind.noun()),
                        !steps.is_empty() && !dirty && !busy,
                        false,
                    );
                    if ok {
                        out.push(Out::Then(
                            flow_op(format!("Finish {branch}"), steps),
                            After::FlowFinish(Paused {
                                repo: tab.path.clone(),
                                kind,
                                branch: branch.clone(),
                                opts: opts.clone(),
                            }),
                        ));
                    }
                    !(ok || cancel)
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::branchops::tests::{git, git_out};
    use std::fs;

    fn cfg() -> FlowCfg {
        let mut c = FlowCfg::defaults(&["main"]);
        c.tag_prefix = "v".into();
        c
    }

    fn cmd(steps: &[Vec<String>]) -> Vec<String> {
        commands(steps)
    }

    #[test]
    fn kinds_defaults_and_init() {
        let c = cfg();
        assert_eq!(c.master, "main");
        assert_eq!(FlowCfg::defaults(&["master", "dev"]).develop, "dev");
        assert_eq!(c.kind_of("feature/login"), Some((Kind::Feature, "login")));
        assert_eq!(c.kind_of("hotfix/1.0.1"), Some((Kind::Hotfix, "1.0.1")));
        assert_eq!(c.kind_of("feature/"), None);
        assert_eq!(c.kind_of("main"), None);
        let steps = cmd(&init_steps(&c, false));
        assert_eq!(
            steps.first().unwrap(),
            "git config gitflow.branch.master main"
        );
        assert_eq!(steps.last().unwrap(), "git branch develop main");
        assert!(steps.contains(&"git config gitflow.prefix.versiontag v".to_string()));
        assert!(!cmd(&init_steps(&c, true))
            .iter()
            .any(|s| s.contains("git branch")));
        assert_eq!(
            cmd(&start_steps(&c, Kind::Hotfix, "1.0.1", "main")),
            [
                "git checkout -b hotfix/1.0.1 main",
                "git config gitflow.branch.hotfix/1.0.1.base main"
            ]
        );
    }

    #[test]
    fn finish_plans() {
        let c = cfg();
        let fresh = State {
            current: Some("feature/login".into()),
            branch_exists: true,
            ..Default::default()
        };
        assert_eq!(
            cmd(&finish_steps(
                &c,
                Kind::Feature,
                "feature/login",
                &FinishOpts::default(),
                &fresh
            )),
            [
                "git checkout develop",
                "git merge --no-ff -m \"Merge branch 'feature/login' into develop\" feature/login",
                "git branch -d feature/login",
            ]
        );
        let squash = FinishOpts {
            squash: true,
            push: Some("origin".into()),
            ..Default::default()
        };
        let on_remote = State {
            on_remote: true,
            ..fresh.clone()
        };
        let s = cmd(&finish_steps(
            &c,
            Kind::Feature,
            "feature/login",
            &squash,
            &on_remote,
        ));
        assert_eq!(s[1], "git merge --squash feature/login");
        assert!(s[2].starts_with("git commit -m"));
        assert_eq!(s[3], "git branch -D feature/login");
        assert_eq!(s[4], "git push origin develop");
        assert_eq!(s[5], "git push origin --delete feature/login");

        let rel = FinishOpts {
            tag: true,
            push: Some("origin".into()),
            ..Default::default()
        };
        let st = State {
            current: Some("release/1.2".into()),
            branch_exists: true,
            ..Default::default()
        };
        assert_eq!(
            cmd(&finish_steps(&c, Kind::Release, "release/1.2", &rel, &st)),
            [
                "git checkout main",
                "git merge --no-ff -m \"Merge branch 'release/1.2'\" release/1.2",
                "git tag -a v1.2 -m 'Release 1.2' main",
                "git checkout develop",
                "git merge --no-ff -m \"Merge branch 'release/1.2' into develop\" release/1.2",
                "git branch -d release/1.2",
                "git push origin develop main refs/tags/v1.2",
            ]
        );
        // resumed after the develop merge stopped and was concluded: delete + push left
        let resumed = State {
            current: Some("develop".into()),
            branch_exists: true,
            merged_master: true,
            merged_develop: true,
            tag_exists: true,
            ..Default::default()
        };
        assert_eq!(
            cmd(&finish_steps(
                &c,
                Kind::Release,
                "release/1.2",
                &rel,
                &resumed
            )),
            [
                "git branch -d release/1.2",
                "git push origin develop main refs/tags/v1.2"
            ]
        );
        // kept, nothing to push, all done → nothing
        let keep = FinishOpts {
            keep: true,
            tag: true,
            ..Default::default()
        };
        assert!(finish_steps(&c, Kind::Release, "release/1.2", &keep, &resumed).is_empty());
        // a feature started from main goes back to main
        let based = State {
            base: Some("main".into()),
            ..fresh
        };
        assert_eq!(
            cmd(&finish_steps(
                &c,
                Kind::Feature,
                "feature/login",
                &FinishOpts::default(),
                &based
            ))[0],
            "git checkout main"
        );
    }

    fn run(d: &std::path::Path, steps: Vec<Vec<String>>) -> crate::git::CmdOutput {
        flow_op("t".into(), steps).run(d)
    }

    #[test]
    fn end_to_end_feature_and_release() {
        let t = tempfile::tempdir().unwrap();
        let bare = tempfile::tempdir().unwrap();
        let d = t.path();
        git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "Tester"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        git(d, &["config", "tag.gpgsign", "false"]);
        fs::write(d.join("app.txt"), "v0\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "first"]);
        let url = format!("file://{}", bare.path().display());
        git(d, &["remote", "add", "origin", &url]);
        git(d, &["push", "-q", "-u", "origin", "main"]);

        // init
        let c = cfg();
        assert!(run(d, init_steps(&c, false)).ok);
        let repo = Repository::open(d).unwrap();
        assert_eq!(read(&repo), Some(c.clone()));

        // feature: start, commit, finish (+ push)
        assert!(run(d, start_steps(&c, Kind::Feature, "login", "develop")).ok);
        fs::write(d.join("login.txt"), "login\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "login page"]);
        let opts = FinishOpts {
            push: Some("origin".into()),
            ..Default::default()
        };
        let repo = Repository::open(d).unwrap();
        let st = state(&repo, &c, Kind::Feature, "feature/login", Some("origin"));
        assert_eq!(st.base.as_deref(), Some("develop"));
        assert!(!st.merged_develop);
        let out = run(
            d,
            finish_steps(&c, Kind::Feature, "feature/login", &opts, &st),
        );
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(d, &["branch", "--show-current"]), "develop");
        assert!(!git_out(d, &["branch"]).contains("feature/login"));
        assert_eq!(
            git_out(d, &["log", "-1", "--format=%P"]).split(' ').count(),
            2
        );
        assert!(git_out(bare.path(), &["branch"]).contains("develop"));

        // release with a conflict on the way back into develop
        assert!(run(d, start_steps(&c, Kind::Release, "1.0", "develop")).ok);
        fs::write(d.join("app.txt"), "v1.0\n").unwrap();
        git(d, &["commit", "-q", "-am", "bump to 1.0"]);
        git(d, &["checkout", "-q", "develop"]);
        fs::write(d.join("app.txt"), "next\n").unwrap();
        git(d, &["commit", "-q", "-am", "work for later"]);
        git(d, &["checkout", "-q", "release/1.0"]);
        let rel = FinishOpts {
            tag: true,
            push: Some("origin".into()),
            ..Default::default()
        };
        let repo = Repository::open(d).unwrap();
        let st = state(&repo, &c, Kind::Release, "release/1.0", Some("origin"));
        let out = run(d, finish_steps(&c, Kind::Release, "release/1.0", &rel, &st));
        assert!(!out.ok, "stops on the develop conflict");
        assert_eq!(git_out(d, &["describe", "--tags", "main"]), "v1.0");
        assert_eq!(git_out(d, &["cat-file", "-t", "v1.0"]), "tag");
        // resolve like a person would, then plan again: only what's left
        fs::write(d.join("app.txt"), "v1.0\nnext\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["-c", "core.editor=true", "merge", "--continue"]);
        let repo = Repository::open(d).unwrap();
        let st = state(&repo, &c, Kind::Release, "release/1.0", Some("origin"));
        assert!(st.merged_master && st.merged_develop && st.tag_exists);
        let left = finish_steps(&c, Kind::Release, "release/1.0", &rel, &st);
        assert_eq!(
            cmd(&left),
            [
                "git branch -d release/1.0",
                "git push origin develop main refs/tags/v1.0"
            ]
        );
        let out = run(d, left);
        assert!(out.ok, "{}", out.text);
        assert_eq!(git_out(bare.path(), &["tag"]), "v1.0");
        assert!(git_out(bare.path(), &["log", "-1", "--format=%s", "main"]).contains("release/1.0"));
    }

    #[test]
    fn squash_counts_as_merged() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.name", "T"]);
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "commit.gpgsign", "false"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(d, &["checkout", "-q", "-b", "feature/x"]);
        fs::write(d.join("x.txt"), "x\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "x"]);
        git(d, &["checkout", "-q", "main"]);
        let repo = Repository::open(d).unwrap();
        assert!(!merged(&repo, "main", "feature/x"));
        git(d, &["merge", "-q", "--squash", "feature/x"]);
        git(d, &["commit", "-q", "-m", "squashed"]);
        assert!(merged(&repo, "main", "feature/x"));
        assert!(merged(&repo, "main", "gone/branch"));
    }
}
