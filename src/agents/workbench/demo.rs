//! Dev only (`FOXGIT_DEMO=agentsfake:workbench|review|split|split3`): the made-up "Write tests
//! for the orders API" chat of `Agents::demo_fill` dressed up as the approved mock-up — a turn
//! running (live line, a finished turn's card, Steps tray, the inspector on Changes with a
//! terminal), finished with changes (Review & merge), or the inspector on Files with a dev
//! server. Nothing here starts an agent CLI: a "running" turn is a runner nobody feeds.

use super::model::{Meta, Outcome, Tests, TurnStats};
use super::{set_prefs, Prefs, Tab};
use crate::agents::{checkpoint, Agents, Line, Role, Runner, Status};
use eframe::egui;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ORDERS: &str = "pub struct Order {\n    pub id: u64,\n    pub total: u32,\n}\n\n\
pub struct Page {\n    pub page: u32,\n    pub per_page: u32,\n}\n\n\
impl Page {\n    /// `page` from 1, `per_page` clamped to 1..=100 (20 by default).\n    pub fn parse(page: Option<u32>, per_page: Option<u32>) -> Page {\n        Page {\n            page: page.unwrap_or(1).max(1),\n            per_page: per_page.unwrap_or(20).clamp(1, 100),\n        }\n    }\n\n    pub fn offset(&self) -> u32 {\n        (self.page - 1) * self.per_page\n    }\n}\n\n\
pub fn list(db: &Db, page: Page) -> Vec<Order> {\n    // per_page is clamped to 1..=100\n    db.orders().offset(page.offset()).limit(page.per_page)\n}\n";

const TESTS: &str = "use shop::orders::Page;\n\n#[test]\nfn page_zero_is_the_first_page() {\n    assert_eq!(Page::parse(Some(0), None).offset(), 0);\n}\n\n#[test]\nfn per_page_is_clamped() {\n    assert_eq!(Page::parse(None, Some(500)).per_page, 100);\n}\n";

fn line(role: Role, text: &str) -> Line {
    Line::new(role, text.into())
}

fn turn(files: usize, secs: u64, cost: f64, passed: u32) -> Line {
    let s = TurnStats {
        outcome: Outcome::Done,
        files,
        secs,
        cost,
        tests: Some(Tests {
            ok: true,
            passed: Some(passed),
        }),
    };
    let mut l = Line::new(Role::Info, s.text());
    l.meta = Some(Meta::Turn(s));
    l
}

/// Open the inspector on `tab` (the `steps` demo).
pub(in crate::agents) fn tab(ctx: &egui::Context, tab: Tab) {
    set_prefs(
        ctx,
        Prefs {
            tab,
            ..Prefs::default()
        },
    );
}

/// Dress chat `id` up; returns it (the chat to show).
pub(in crate::agents) fn fill(a: &mut Agents, id: u64, which: &str) -> Option<u64> {
    let ctx = a.ctx.clone();
    let t = a.tasks.iter_mut().find(|t| t.id == id)?;
    t.title = "Add pagination to GET /orders".into();
    t.model = "claude-opus-5-5".into();
    t.x.auto_test = true;
    t.x.auto_pr = true;
    t.x.review_text.clear();
    t.x.review_kind = None;
    let wt = t.worktree.clone();
    let _ = std::fs::create_dir_all(wt.join("tests"));
    let _ = std::fs::write(wt.join("src/orders.rs"), ORDERS);
    let mut log = vec![
        line(
            Role::You,
            "Add pagination to GET /orders (page, per_page, default 20, max 100) and tests.",
        ),
        line(Role::Tool, "Read src/orders.rs"),
        line(Role::Tool, "Read src/routes.rs"),
        line(Role::Tool, "Grep fn list"),
        line(Role::Tool, "Edit src/orders.rs"),
        line(Role::Tool, "Edit src/routes.rs"),
        line(Role::Tool, "$ cargo test"),
        line(
            Role::Agent,
            "Added `Page` parsing with bounds, and the handler now slices the query:\n\n\
             ```rust\npub fn list(db: &Db, page: Page) -> Vec<Order> {\n    // per_page is clamped to 1..=100\n    db.orders().offset(page.offset()).limit(page.per_page)\n}\n```",
        ),
        turn(2, 72, 0.18, 41),
    ];
    // a checkpoint before the first message (the card's "checkpoint ↶")
    if let Ok(cp) = checkpoint::take(&wt, &t.ref_base(), 0, 0) {
        t.x.checkpoints = vec![cp];
    }
    let mut prefs = Prefs {
        open: true,
        tab: Tab::Changes,
        term_open: true,
        suggest: true,
    };
    // a shell for the terminal area: no user config, a plain prompt
    let zdot = std::env::temp_dir().join("foxgit-demo-zdotdir");
    let _ = std::fs::create_dir_all(&zdot);
    let _ = std::fs::write(zdot.join(".zshrc"), "PROMPT='$ '\n");
    t.run.envs = vec![
        ("ZDOTDIR".into(), zdot.display().to_string()),
        ("PS1".into(), "$ ".into()),
    ];
    match which {
        "workbench" => {
            let _ = std::fs::write(wt.join("tests/orders.rs"), TESTS);
            let mut step = line(
                Role::You,
                "Now write tests for the edge cases (page 0, per_page 500).",
            );
            step.meta = Some(Meta::Via("step 2 of 4 · sent automatically".into()));
            log.push(step);
            log.push(line(Role::Tool, "Read tests/orders.rs"));
            log.push(line(Role::Tool, "Edit tests/orders.rs"));
            // running: a runner nobody feeds (no agent process)
            let (tx, rx) = channel();
            std::mem::forget(tx);
            t.runner = Some(Runner {
                rx,
                child: Arc::new(Mutex::new(None)),
                got_result: false,
                idle_since: None,
                io: None,
            });
            t.status = Status::Running;
            t.started = Instant::now().checked_sub(Duration::from_secs(133));
            t.x.wb.last_act = Instant::now().checked_sub(Duration::from_secs(42));
            t.cost = 0.42;
            let st = &mut t.x.steps;
            st.sent = vec!["Now write tests for the edge cases (page 0, per_page 500).".into()];
            st.todo = vec!["Run the tests and fix what fails".into(), "Commit".into()];
            st.running = true;
            t.x.wb.attached = vec!["src/orders.rs".into()];
            // a ClickUp task it works on (made up; nothing is written: no status, ticks or
            // comments, and it's already "working")
            t.x.links = vec![crate::clickup::Link {
                id: "86a1b2c3d".into(),
                key: "CU-86a1".into(),
                name: "Paginate the orders list".into(),
                url: crate::clickup::task_url("86a1b2c3d"),
                state: crate::clickup::work::LinkState::Working,
                ..Default::default()
            }];
            if let Some(m) = crate::agents::attach::demo_image() {
                t.x.wb.attached.push(m);
            }
            let out = "clear; printf 'running 41 tests\\ntest orders::page_bounds ... \\033[32mok\\033[0m\\ntest orders::list_paginates ... \\033[32mok\\033[0m\\ntest orders::per_page_is_clamped ... \\033[32mok\\033[0m\\n\\ntest result: \\033[32mok\\033[0m. 41 passed; 0 failed; 0 ignored\\n\\n'";
            let _ = t.run.start(&wt, &ctx, "shell", None);
            let _ = t.run.start(&wt, &ctx, "cargo test", Some(out));
        }
        "review" => {
            let _ = std::fs::write(wt.join("tests/orders.rs"), TESTS);
            log.push(line(
                Role::You,
                "Now write tests for the edge cases (page 0, per_page 500).",
            ));
            log.push(line(Role::Tool, "Edit tests/orders.rs"));
            log.push(line(Role::Tool, "$ cargo test"));
            log.push(line(
                Role::Agent,
                "Added `tests/orders.rs`: page 0 is the first page and `per_page=500` is clamped to 100. All 43 tests pass — ready for review.",
            ));
            log.push(turn(1, 48, 0.09, 43));
            t.status = Status::Idle;
            t.cost = 0.27;
            prefs.term_open = false;
        }
        "split3" => {
            log.push(line(
                Role::You,
                "Run the dev server and check the orders page.",
            ));
            log.push(line(Role::Tool, "$ pnpm dev"));
            log.push(line(
                Role::Agent,
                "The dev server runs on http://localhost:3000 — the orders page shows 20 per page.",
            ));
            let s = TurnStats {
                secs: 21,
                cost: 0.03,
                ..Default::default()
            };
            let mut card = Line::new(Role::Info, s.text());
            card.meta = Some(Meta::Turn(s));
            log.push(card);
            t.status = Status::Idle;
            prefs.tab = Tab::Files;
            let dev = "clear; printf '\\n  \\033[1;32mVITE\\033[0m v6.2.0  ready in 412 ms\\n\\n  ➜  Local:   http://localhost:3000/\\n  ➜  Network: use --host to expose\\n\\n13:42 [hmr] /src/orders.ts\\n'";
            let _ = t.run.start(&wt, &ctx, "dev", Some(dev));
        }
        _ => {
            // split: the inspector on Changes, a terminal under it
            t.status = Status::Idle;
            let _ = t.run.start(&wt, &ctx, "shell", None);
        }
    }
    t.log = log;
    t.refresh_changes();
    t.review.invalidate();
    set_prefs(&ctx, prefs);
    Some(id)
}

const VIZ_FLOW: &str = "Here's the checkout flow as it is on `main`:\n\n\
```mermaid\nflowchart TD\n    A([Customer opens cart]) --> B{Signed in?}\n    B -- No --> C[Sign-in page]\n    C --> B\n    B -- Yes --> D[Review cart]\n    subgraph pay [Payment service]\n        D --> E[[Create payment intent]]\n        E --> F{Card OK?}\n    end\n    F -->|declined| G>Show the error]\n    G -.-> D\n    F -->|approved| H[(orders DB)]\n    H ==> I((Done))\n```\n\n\
And how the services talk to each other:\n\n\
```mermaid\ngraph LR\n    web[เว็บ · Web app] --> api(API)\n    api --> db[(Postgres)]\n    api -.-> q[[Queue]]\n    q --> worker{{Worker}}\n    worker --> db\n```\n";

const VIZ_SEQ: &str = "The payment round trip, step by step:\n\n\
```mermaid\nsequenceDiagram\n    autonumber\n    actor U as ลูกค้า\n    participant W as Web app\n    participant A as API\n    participant P as Payment\n    U->>W: Click \"Pay now\"\n    W->>+A: POST /orders\n    A->>P: Create intent\n    alt card approved\n        P-->>A: approved\n        A-->>W: 201 Created\n    else declined\n        P--xA: declined\n        A-->>W: 402 Payment Required\n    end\n    Note over W,A: retries are idempotent\n    loop every 2 s until paid\n        W->>A: GET /orders/42\n    end\n    A->>A: write the audit log\n    W-->>U: Receipt\n```\n";

const VIZ_CHARTS: &str = "Where the test time goes, and this week's latency:\n\n\
```mermaid\npie showData title Test time by suite (s)\n    \"orders\" : 42.5\n    \"payments\" : 27\n    \"cart\" : 18\n    \"auth\" : 9\n```\n\n\
```mermaid\nxychart-beta\n    title \"Checkout p95 latency (ms)\"\n    x-axis [Mon, Tue, Wed, Thu, Fri, Sat, Sun]\n    y-axis \"ms\" 0 --> 500\n    bar \"p95\" [320, 290, 410, 380, 260, 180, 200]\n    line \"target\" [300, 300, 300, 300, 300, 300, 300]\n```\n\n\
A class diagram isn't drawn — it shows as text:\n\n\
```mermaid\nclassDiagram\n    Order <|-- PaidOrder\n```\n";

const VIZ_RUN: &str = "One test fails on `main` too, so it isn't from this change. Run it yourself:\n\n\
```bash\ncargo test orders\n```\n\n\
or just the one that fails:\n\n\
```console\n$ cargo test orders::totals_add_up -- --nocapture\nrunning 1 test\ntest orders::totals_add_up ... FAILED\n```\n";

const VIZ_OUTPUT: &str = "   Compiling shop v0.1.0 (/tmp/foxgit-demo/Projects/shop-api)\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 3.42s\n     Running unittests src/lib.rs\n\nrunning 4 tests\ntest orders::page_zero_is_the_first_page ... ok\ntest orders::per_page_is_clamped ... ok\ntest orders::list_uses_the_offset ... ok\ntest orders::totals_add_up ... FAILED\n\nfailures:\n\n---- orders::totals_add_up stdout ----\nthread 'orders::totals_add_up' panicked at src/orders.rs:41:9:\nassertion `left == right` failed\n  left: 1249\n right: 1250\n\ntest result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n";

impl Agents {
    /// Dev only (`FOXGIT_DEMO=agentsfake:chat,chatviz[:flow|seq|charts|run]`): answers with
    /// Mermaid flowcharts, a sequence diagram, a pie and a bar / line chart, and shell blocks —
    /// the bash one with a finished run's output under it (made up: nothing runs).
    pub fn demo_viz(&mut self, id: u64, which: &str) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let all = which.is_empty() || which == "all";
        let parts = [
            ("flow", "How does checkout work now?", VIZ_FLOW),
            ("seq", "What happens when someone pays?", VIZ_SEQ),
            (
                "charts",
                "Any numbers on the tests and latency?",
                VIZ_CHARTS,
            ),
            ("run", "Do the tests pass?", VIZ_RUN),
        ];
        for (key, ask, answer) in parts {
            if !all && which != key {
                continue;
            }
            t.log.push(line(Role::You, ask));
            t.log.push(line(Role::Agent, answer));
            if key == "run" {
                let at = t.log.len() - 1;
                let run = super::coderun::Run::finished("cargo test orders", VIZ_OUTPUT, 101, 4.1);
                t.x.wb.runs.insert((at, 0), run);
            }
        }
    }
}
