//! Parsing (sample answers shaped like the ones in ClickUp's API reference), queries, prompts,
//! the ```` ```clickup-done ```` block, checklist matching, branch names, status choice and the
//! write-back plans.

use super::work::*;
use super::*;

fn status(name: &str, kind: &str, order: i64) -> Status {
    Status {
        name: name.into(),
        color: "#d3d3d3".into(),
        kind: kind.into(),
        order,
    }
}

fn item(id: &str, name: &str, resolved: bool) -> CheckItem {
    CheckItem {
        checklist: "cl-1".into(),
        id: id.into(),
        name: name.into(),
        resolved,
        depth: 0,
    }
}

/// `GET /task/{id}?include_subtasks=true&include_markdown_description=true` as documented.
fn detail_json() -> Value {
    serde_json::from_str(
        r##"{
        "id": "86abc1234", "custom_id": "DEV-12", "custom_item_id": 0, "name": "Fix login with SSO",
        "text_content": "Users can't log in", "description": "Users can't log in",
        "markdown_description": "Users **can't** log in when SSO is on.",
        "status": {"id": "p1_x", "status": "to do", "color": "#d3d3d3", "orderindex": 0, "type": "open"},
        "orderindex": "1.0000", "date_created": "1567780450202", "date_updated": "1567780450999",
        "date_closed": null, "date_done": null, "archived": false,
        "creator": {"id": 183, "username": "Alex", "color": "#827718", "email": "a@x.io", "profilePicture": null},
        "assignees": [{"id": 7, "username": "Mali", "color": "#000", "initials": "M", "email": "m@x.io", "profilePicture": null}],
        "group_assignees": [], "watchers": [],
        "checklists": [{
            "id": "cl-1", "task_id": "86abc1234", "name": "Done when", "date_created": "1714661812846",
            "orderindex": "1", "creator": 183, "resolved": 1, "unresolved": 3,
            "items": [
                {"id": "i-2", "name": "Add tests", "orderindex": 1, "assignee": null, "resolved": false, "parent": null, "date_created": "1", "children": [
                    {"id": "i-3", "name": "Unit tests", "orderindex": 0, "assignee": null, "resolved": false, "parent": "i-2", "date_created": "1", "children": []}
                ]},
                {"id": "i-1", "name": "Reproduce it", "orderindex": 0, "assignee": null, "resolved": true, "parent": null, "date_created": "1", "children": []},
                {"id": "i-4", "name": "Update the docs", "orderindex": 2, "assignee": null, "resolved": false, "parent": null, "date_created": "1", "children": []}
            ]
        }, {
            "id": "cl-2", "task_id": "86abc1234", "name": "Review", "orderindex": "2", "resolved": 0, "unresolved": 2,
            "items": [
                {"id": "j-1", "name": "Ask Ann", "orderindex": 0, "resolved": false, "parent": null, "children": ["j-2"]},
                {"id": "j-2", "name": "Ann approved", "orderindex": 1, "resolved": false, "parent": "j-1", "children": []}
            ]
        }],
        "tags": [], "parent": null, "top_level_parent": null,
        "priority": {"color": "#f50000", "id": "2", "orderindex": "2", "priority": "high"},
        "due_date": "1508369194377", "start_date": null, "points": 3, "time_estimate": null,
        "custom_fields": [], "dependencies": [], "linked_tasks": [], "locations": [],
        "team_id": "9001", "url": "https://app.clickup.com/t/86abc1234",
        "permission_level": "create",
        "list": {"id": "15505202", "name": "Sprint Backlog", "access": true},
        "project": {"id": "6992470", "name": "Mobile Squad", "hidden": false, "access": true},
        "folder": {"id": "6992470", "name": "Mobile Squad", "hidden": false, "access": true},
        "space": {"id": "7002367"},
        "subtasks": [
            {"id": "86abc9", "name": "Log the SSO error", "status": {"status": "in progress", "orderindex": 1, "color": "#4194f6", "type": "custom"},
             "orderindex": "1", "date_created": "1", "date_updated": "1", "archived": false, "assignees": [], "parent": "86abc1234", "url": "https://app.clickup.com/t/86abc9"}
        ]
    }"##,
    )
    .unwrap()
}

fn comments_json() -> Value {
    json!({"comments": [
        {"id": "458", "comment": [{"text": "older"}], "comment_text": "older", "user": {"id": 1, "username": "Ann", "email": "a@x", "color": "#000", "profilePicture": null, "initials": "A"},
         "resolved": false, "assignee": null, "assigned_by": null, "reactions": [], "date": "1568036964079"},
        {"id": "459", "comment": [{"text": "newer"}], "comment_text": "newer one", "user": {"id": 7, "username": "Mali"},
         "resolved": false, "assignee": null, "assigned_by": null, "reactions": [], "date": "1568036999999"},
        {"id": "460", "comment_text": "   ", "user": {"id": 7, "username": "Mali"}, "date": "1568037000000"}
    ]})
}

fn detail() -> Detail {
    let mut d = parse_detail(&detail_json()).unwrap();
    d.comments = parse_comments(&comments_json());
    d
}

#[test]
fn parses_user_teams_and_errors() {
    let u = parse_user(
        &json!({"user": {"id": 123, "username": "John Doe", "email": "user@company.com",
        "color": "#000000", "profilePicture": "https://clickup.com/avatar.jpg", "initials": "JD",
        "week_start_day": 0, "global_font_support": false, "timezone": "America/Los_Angeles"}}),
    )
    .unwrap();
    assert_eq!((u.id, u.name.as_str()), (123, "John Doe"));
    assert!(parse_user(&json!({"err": "x"})).is_err());
    let teams = parse_teams(
        &json!({"teams": [{"id": "1234", "name": "My ClickUp Workspace", "color": "#000000",
        "avatar": "https://clickup.com/avatar.jpg", "members": [{"user": {"id": 123, "username": "John Doe"}}]}]}),
    );
    assert_eq!(
        teams,
        vec![Team {
            id: "1234".into(),
            name: "My ClickUp Workspace".into()
        }]
    );
    assert!(parse_teams(&json!({})).is_empty());
    // error bodies
    let bad = r#"{"err":"Token invalid","ECODE":"OAUTH_025"}"#;
    assert!(api_error(401, bad).contains("rejected the token"));
    assert!(
        api_error(400, bad).contains("rejected the token"),
        "by its code"
    );
    assert!(api_error(429, "").contains("rate limit"));
    assert_eq!(
        api_error(404, r#"{"err":"Task not found","ECODE":"ITEM_013"}"#),
        "ClickUp: Task not found (ITEM_013)"
    );
    assert_eq!(api_error(500, "<html>oops</html>"), "ClickUp: HTTP 500");
}

#[test]
fn parses_the_task_list() {
    // the documented sample (custom_id null, priority object, due date as a string)
    let body = json!({"tasks": [
        {"id": "9hx", "custom_id": null, "custom_item_id": 0, "name": "Fix login bug",
         "status": {"id": "p7001234_FxGmgrnk", "status": "in progress", "color": "#d3d3d3", "orderindex": 1, "type": "custom"},
         "date_updated": "1567780450202", "assignees": [], "parent": null,
         "priority": {"color": "#f50000", "id": "1", "orderindex": "1", "priority": "urgent"},
         "due_date": "1508369194377", "team_id": "7002367", "url": "https://app.clickup.com/t/9hx",
         "list": {"id": "15505202", "name": "Sprint Backlog", "access": true},
         "folder": {"id": "6992470", "name": "Mobile Squad", "hidden": false, "access": true},
         "space": {"id": "7002367"}},
        {"id": "86b2", "custom_id": "WEB-7", "name": "Sub", "status": {"status": "to do", "type": "open", "orderindex": "0", "color": "#ccc"},
         "priority": null, "due_date": null, "assignees": [{"id": 7, "username": "Mali"}], "parent": "9hx",
         "list": {"id": "1", "name": "L"}, "folder": {"id": "2", "name": "hidden"}, "space": {"id": "3"}, "url": ""}
    ], "last_page": true});
    let (tasks, last) = parse_tasks(&body);
    assert!(last);
    assert_eq!(tasks.len(), 2);
    let t = &tasks[0];
    assert_eq!((t.id.as_str(), t.custom_id.as_deref()), ("9hx", None));
    assert_eq!(t.key(), "#9hx");
    assert_eq!(t.commit_ref(), "CU-9hx");
    assert_eq!(
        (
            t.status.name.as_str(),
            t.status.kind.as_str(),
            t.status.order
        ),
        ("in progress", "custom", 1)
    );
    assert_eq!((t.priority, t.priority_label.as_str()), (1, "urgent"));
    assert_eq!(t.due, Some(1508369194377));
    assert_eq!(t.updated, Some(1567780450202));
    assert_eq!(
        (t.list.id.as_str(), t.list.name.as_str()),
        ("15505202", "Sprint Backlog")
    );
    assert_eq!((t.space.as_str(), t.team.as_str()), ("7002367", "7002367"));
    let s = &tasks[1];
    assert_eq!(
        (s.key(), s.commit_ref()),
        ("WEB-7".to_string(), "WEB-7".to_string())
    );
    assert_eq!(
        (s.priority, s.due, s.parent.as_deref()),
        (0, None, Some("9hx"))
    );
    let names: Vec<&str> = s.assignees.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["Mali"]);
    assert_eq!(s.status.order, 0, "orderindex as a string");
    // no last_page: a short page is the last one
    let (_, last) = parse_tasks(&json!({"tasks": []}));
    assert!(last);
    let full: Vec<Value> = (0..100).map(|i| json!({"id": format!("t{i}")})).collect();
    assert!(!parse_tasks(&json!({ "tasks": full })).1);
    // priority given as a number (the schema's form)
    assert_eq!(
        parse_task(&json!({"id": "a", "priority": 3})).priority_label,
        "normal"
    );
}

#[test]
fn parses_a_task_with_checklists_subtasks_and_comments() {
    let d = detail();
    assert_eq!(d.markdown, "Users **can't** log in when SSO is on.");
    assert_eq!(d.task.key(), "DEV-12");
    let items = d.items();
    let names: Vec<(&str, u8, bool)> = items
        .iter()
        .map(|i| (i.name.as_str(), i.depth, i.resolved))
        .collect();
    assert_eq!(
        names,
        vec![
            ("Reproduce it", 0, true),
            ("Add tests", 0, false),
            ("Unit tests", 1, false),
            ("Update the docs", 0, false),
            ("Ask Ann", 0, false),
            ("Ann approved", 1, false),
        ],
        "ordered, nested items right after their parent (children as objects or as ids)"
    );
    assert_eq!(d.checklists[1].items[1].checklist, "cl-2");
    assert_eq!(d.subtasks.len(), 1);
    assert_eq!(d.subtasks[0].status.name, "in progress");
    let c = &d.comments;
    assert_eq!(c.len(), 2, "empty comments dropped");
    assert_eq!(
        (c[0].author.as_str(), c[0].text.as_str()),
        ("Mali", "newer one"),
        "newest first"
    );
    // no markdown: the plain text
    let mut v = detail_json();
    v["markdown_description"] = json!("");
    assert_eq!(parse_detail(&v).unwrap().markdown, "Users can't log in");
    assert!(parse_detail(&json!({"err": "Task not found", "ECODE": "ITEM_013"})).is_err());
}

#[test]
fn parses_statuses_spaces_and_lists() {
    let list = json!({"id": "124", "name": "Updated List Name", "statuses": [
        {"status": "complete", "orderindex": 2, "color": "#6bc950", "type": "closed"},
        {"status": "to do", "orderindex": 0, "color": "#d3d3d3", "type": "open"},
        {"status": "in progress", "orderindex": 1, "color": "#4194f6", "type": "custom"}
    ]});
    let st = parse_statuses(&list);
    assert_eq!(
        st.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["to do", "in progress", "complete"],
        "in order"
    );
    assert!(st[2].finished() && !st[1].finished());
    let spaces = parse_spaces(
        &json!({"spaces": [{"id": "790", "name": "Updated Space Name", "private": false, "statuses": [], "multiple_assignees": false, "features": {}}]}),
    );
    assert_eq!(spaces[0].name, "Updated Space Name");
    let folders = json!({"folders": [{"id": "457", "name": "Shop", "orderindex": 0, "override_statuses": false, "hidden": false,
        "space": {"id": "789", "name": "S"}, "task_count": "0", "lists": [{"id": "l1", "name": "Sprint 12"}, {"id": "l2", "name": "Bugs"}]}]});
    let folderless = json!({"lists": [{"id": "l3", "name": "Inbox", "orderindex": 0, "status": null, "priority": null, "assignee": null,
        "task_count": null, "due_date": null, "start_date": null, "folder": {"id": "1", "name": "hidden", "hidden": true, "access": true},
        "space": {"id": "789", "name": "S", "access": true}, "archived": false, "override_statuses": false, "permission_level": "create"}]});
    let lists = parse_lists(&folders, &folderless);
    assert_eq!(
        lists.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["Shop / Sprint 12", "Shop / Bugs", "Inbox"]
    );
    // folders listed without their lists (as in the reference's example): read them on their own
    let bare =
        json!({"folders": [{"id": "1", "name": "F", "lists": []}, {"id": "2", "name": "G"}]});
    assert_eq!(parse_lists(&bare, &json!({})), vec![]);
    assert_eq!(
        folders_without_lists(&bare),
        vec![
            ("1".to_string(), "F".to_string()),
            ("2".to_string(), "G".to_string())
        ]
    );
    assert!(folders_without_lists(&folders).is_empty());
}

#[test]
fn queries_and_rate_limits() {
    assert_eq!(enc("assignees[]"), "assignees%5B%5D");
    assert_eq!(enc("in progress"), "in%20progress");
    let q = Query {
        team: "9001".into(),
        assignee: Some(7),
        space: Some("s 1".into()),
        list: Some("l1".into()),
        lists: Vec::new(),
        include_closed: true,
    };
    assert_eq!(
        tasks_path(&q, 2),
        "/team/9001/task?page=2&order_by=updated&subtasks=true&include_closed=true&assignees%5B%5D=7&space_ids%5B%5D=s%201&list_ids%5B%5D=l1"
    );
    let all = Query {
        team: "9001".into(),
        ..Default::default()
    };
    assert_eq!(
        tasks_path(&all, 0),
        "/team/9001/task?page=0&order_by=updated&subtasks=true"
    );
    assert_eq!(
        task_path("86abc"),
        "/task/86abc?include_subtasks=true&include_markdown_description=true"
    );
    assert_eq!(comments_path("86abc"), "/task/86abc/comment");
    assert_eq!(
        custom_url("9001", "DEV-12"),
        "https://app.clickup.com/t/9001/DEV-12"
    );
    // 429: until the reset time, else a growing pause
    assert_eq!(retry_after(Some("1000"), 990, 0), 10);
    assert_eq!(retry_after(Some("1000"), 1000, 0), 2);
    assert_eq!(retry_after(Some("99999"), 0, 0), 65, "capped");
    assert_eq!(retry_after(None, 0, 1), 2);
    assert_eq!(retry_after(Some("x"), 0, 3), 8);
}

#[test]
fn finds_clickup_ids_in_commit_messages() {
    let ids: HashSet<String> = ["86abc1234".to_string()].into_iter().collect();
    let prefixes = vec!["DEV".to_string()];
    let found = find_ids(
        "DEV-12: fix login (CU-86xyz987, #86abc1234)\n\nMerge branch 'cu/dev-12-fix-login' — also #12 and #ffffff",
        "9001",
        &prefixes,
        &ids,
    );
    let labels: Vec<&str> = found.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(labels, ["DEV-12", "CU-86xyz987", "#86abc1234"]);
    assert_eq!(found[0].url, "https://app.clickup.com/t/9001/DEV-12");
    assert_eq!(found[1].url, "https://app.clickup.com/t/86xyz987");
    // not ClickUp
    assert!(find_ids(
        "UTF-8 SHA-256 CU-abc CU-12 xCU-86abc12 DEV-0 #86abc",
        "9001",
        &prefixes,
        &ids
    )
    .is_empty());
    assert_eq!(
        find_ids("cu_86abc1234 ไทย", "9001", &[], &HashSet::new())[0].label,
        "CU-86abc1234"
    );
}

#[test]
fn saved_config_defaults_and_mapping() {
    let c: Config = serde_json::from_value(json!({})).unwrap();
    assert!(c.move_status && c.tick && c.comment, "all on at first");
    let c: Config = serde_json::from_value(json!({"account": "Mali", "tick": false})).unwrap();
    assert_eq!(
        (c.account.as_deref(), c.tick, c.comment),
        (Some("Mali"), false, true)
    );
    let mut c = Config::default();
    c.set_space_repo(SpaceRepo {
        space_id: "s1".into(),
        space: "Eng".into(),
        repo: "/repos/shop".into(),
    });
    c.set_list_repo(ListRepo {
        list_id: "l2".into(),
        repo: "/repos/web".into(),
        ..Default::default()
    });
    assert_eq!(
        c.repo_for("l1", "s1"),
        Some(&PathBuf::from("/repos/shop")),
        "space default"
    );
    assert_eq!(
        c.repo_for("l2", "s1"),
        Some(&PathBuf::from("/repos/web")),
        "list first"
    );
    assert_eq!(c.repo_for("l9", "s9"), None);
    assert_eq!(c.repo_for("l9", ""), None);
    c.set_list_repo(ListRepo {
        list_id: "l2".into(),
        repo: "/repos/other".into(),
        ..Default::default()
    });
    assert_eq!(c.lists.len(), 1, "replaced");
    c.set_status("l2", "doing");
    c.set_status("l2", "");
    assert_eq!(c.status_for("l2"), Some(""));
    assert_eq!(c.status_for("l1"), None);
}

#[test]
fn the_prompt_has_everything_the_agent_needs() {
    let p = task_prompt(&detail());
    assert!(p.starts_with("Work on ClickUp task DEV-12: Fix login with SSO\nClickUp task id: 86abc1234\nLink: https://app.clickup.com/t/86abc1234\n"), "{p}");
    assert!(p.contains("Status: to do · Priority: high · List: Sprint Backlog"));
    assert!(p.contains("## Description\nUsers **can't** log in when SSO is on."));
    assert!(p.contains("- [x] Reproduce it\n- [ ] Add tests\n  - [ ] Unit tests\n"));
    assert!(p.contains("## Subtasks\n- Log the SSO error (in progress)"));
    assert!(p.contains("- Mali: newer one\n- Ann: older"));
    assert!(p.contains("mentions DEV-12"));
    assert!(p.contains("```clickup-done\nItem text\n```"));
    assert!(p.contains(&tag("86abc1234")));
    // nothing left to tick: no done block asked for; long comments are cut
    let mut d = detail();
    for c in &mut d.checklists {
        for i in &mut c.items {
            i.resolved = true;
        }
    }
    d.comments[0].text = "x".repeat(2000);
    let p = task_prompt(&d);
    assert!(!p.contains("clickup-done"));
    assert!(p.contains(&format!("- Mali: {}…", "x".repeat(400))));
}

#[test]
fn reads_the_done_block() {
    assert_eq!(parse_done("All done, no block."), None);
    let text = "Here's what I did.\n\n```clickup-done\n- [x] Add tests\n* Unit tests\n1. `Update the docs`\n- [ ] Ask Ann\n\n(none)\n```\nBye";
    assert_eq!(
        parse_done(text).unwrap(),
        ["Add tests", "Unit tests", "Update the docs"],
        "bullets, numbers and quotes off; unticked boxes and 'none' skipped"
    );
    // the last block counts; other fences / case / spaces
    let text =
        "```clickup-done\nold\n```\n\n``` ClickUp-Done\n  ✔ Add tests  \n✅ “Unit tests”\n```";
    assert_eq!(parse_done(text).unwrap(), ["Add tests", "Unit tests"]);
    assert_eq!(
        parse_done("```clickup-done\n```").unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        parse_done("```clickup-done\nAdd tests").unwrap(),
        ["Add tests"],
        "unclosed"
    );
    assert_eq!(parse_done("```rust\nfn x() {}\n```"), None);
}

#[test]
fn matches_checklist_items_carefully() {
    let items = vec![
        item("1", "Add tests", false),
        item("2", "Update the docs!", false),
        item("3", "Reproduce it", true),
        item("4", "Write tests", false),
        item("5", "Write tests", false),
        item("6", "ทดสอบหน้าเข้าสู่ระบบ", false),
    ];
    let done: Vec<String> = [
        "Add tests",
        "update the docs",
        "Reproduce it",
        "Write tests",
        "Add more tests",
        "ทดสอบหน้าเข้าสู่ระบบ",
        "add tests",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let m = match_items(&done, &items);
    assert_eq!(m.tick, vec![0, 1, 5], "exact, loose and Thai; each once");
    assert_eq!(m.already, vec![2]);
    assert_eq!(m.ambiguous, vec!["Write tests"]);
    assert_eq!(m.unmatched, vec!["Add more tests"]);
    assert_eq!(normalize("  Update — the “docs”!  "), "update the docs");
}

#[test]
fn branch_names() {
    let d = detail();
    assert_eq!(branch_for(&d.task), "cu/DEV-12-fix-login-with-sso");
    let mut t = d.task.clone();
    t.custom_id = None;
    t.name = "ไทย only".into();
    assert_eq!(branch_for(&t), "cu/86abc1234-only");
    t.name = "ไทย".into();
    assert_eq!(branch_for(&t), "cu/86abc1234");
    assert!(crate::linear::valid_branch(&branch_for(&d.task)));
    let l = |key: &str| Link {
        key: key.into(),
        name: "Fix it".into(),
        ..Default::default()
    };
    let (a, b, c, e) = (l("DEV-1"), l("#86x"), l("DEV-3"), l("DEV-4"));
    assert_eq!(batch_branch(&[&a]), "cu/DEV-1-fix-it");
    assert_eq!(batch_branch(&[&a, &b]), "cu/DEV-1-86x");
    assert_eq!(
        batch_branch(&[&a, &b, &c, &e]),
        "cu/DEV-1-86x-DEV-3-and-1-more"
    );
    assert_eq!(batch_title(&[&a, &b, &c]), "DEV-1 Fix it (+2 more)");
    assert_eq!(batch_title(&[&a]), "DEV-1 Fix it");
}

#[test]
fn picks_the_in_progress_status() {
    let st = vec![
        status("to do", "open", 0),
        status("ready", "custom", 1),
        status("In Progress", "custom", 2),
        status("review", "custom", 3),
        status("complete", "closed", 4),
    ];
    assert_eq!(choose_progress(&st).unwrap().name, "In Progress");
    assert_eq!(
        choose_progress(&st[..2]).unwrap().name,
        "ready",
        "first custom one"
    );
    assert!(choose_progress(&[status("open", "open", 0), status("closed", "closed", 1)]).is_none());
    let todo = status("to do", "open", 0);
    assert_eq!(
        status_target(&todo, &st, None).as_deref(),
        Some("In Progress")
    );
    assert_eq!(
        status_target(&todo, &st, Some("review")).as_deref(),
        Some("review"),
        "picked for the list"
    );
    assert_eq!(status_target(&todo, &st, Some("")), None, "don't move");
    assert_eq!(
        status_target(&status("in progress", "custom", 2), &st, None),
        None,
        "there already"
    );
    assert_eq!(
        status_target(&status("review", "custom", 3), &st, None),
        None,
        "further along"
    );
    assert_eq!(
        status_target(&status("complete", "closed", 4), &st, None),
        None,
        "done"
    );
    assert_eq!(
        status_target(&todo, &[], Some("doing")).as_deref(),
        Some("doing"),
        "statuses not read"
    );
    assert_eq!(status_target(&todo, &[], None), None);
    assert_eq!(
        status_target(&todo, &st, Some("gone")).as_deref(),
        Some("In Progress"),
        "a removed status"
    );
}

#[test]
fn prepared_tasks_follow_the_write_back_choices() {
    let d = detail();
    let all = WriteOpts {
        move_status: true,
        tick: true,
        comment: true,
        pr: false,
    };
    let p = prepare(&d, Some("in progress"), None, all);
    assert_eq!(p.branch, "cu/DEV-12-fix-login-with-sso");
    assert!(p.prompt.contains(&tag("86abc1234")));
    let l = &p.link;
    assert_eq!(
        (l.id.as_str(), l.key.as_str(), l.status_to.as_str()),
        ("86abc1234", "DEV-12", "in progress")
    );
    assert!(l.tick && l.comment);
    assert_eq!(l.items.len(), 6);
    let none = WriteOpts {
        move_status: false,
        tick: false,
        comment: false,
        pr: false,
    };
    let l = prepare(&d, Some("in progress"), None, none).link;
    assert!(
        l.status_to.is_empty() && !l.tick && !l.comment,
        "nothing written"
    );
    assert!(plan_started(&l).is_none());
    assert!(
        plan_finished(
            &l,
            "```clickup-done\nAdd tests\n```",
            AfterDone {
                comment: true,
                move_done: false
            },
            Some(1),
            "b",
            "Claude Code"
        )
        .calls
        .len()
            == 1,
        "only the comment asked for here"
    );
    assert!(plan_pr(&l, "https://github.com/a/b/pull/1", on_pr(&l)).is_empty());
}

#[test]
fn write_back_plans() {
    let l = prepare(
        &detail(),
        Some("in progress"),
        None,
        WriteOpts {
            move_status: true,
            tick: true,
            comment: true,
            pr: false,
        },
    )
    .link;
    let s = plan_started(&l).unwrap();
    assert_eq!(
        s.call,
        Call::put("/task/86abc1234".into(), json!({"status": "in progress"}))
    );
    let text = "Done.\n```clickup-done\nAdd tests\nUnit tests\nReproduce it\nSomething else\n```";
    let plan = plan_finished(
        &l,
        text,
        on_finished(&l),
        Some(3),
        "cu/DEV-12-fix",
        "Claude Code",
    );
    let calls: Vec<(&str, &str)> = plan
        .calls
        .iter()
        .map(|p| (p.call.method, p.call.path.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("PUT", "/checklist/cl-1/checklist_item/i-2"),
            ("PUT", "/checklist/cl-1/checklist_item/i-3"),
            ("POST", "/task/86abc1234/comment"),
        ],
        "resolved items aren't ticked again"
    );
    assert_eq!(plan.calls[0].call.body, Some(json!({"resolved": true})));
    let body = plan.calls[2].call.body.clone().unwrap();
    assert_eq!(
        body["comment_text"],
        "Claude Code finished work on this task in FoxLayers.\nBranch: cu/DEV-12-fix\nFiles changed: 3\nChecklist items ticked: 2"
    );
    assert_eq!(body["notify_all"], false);
    assert_eq!(plan.notes.len(), 1);
    assert!(plan.notes[0].0.contains("“Something else”"));
    // no block: a note, no ticks; comment only when asked (the first time)
    let plan = plan_finished(
        &l,
        "Done, no block",
        AfterDone::default(),
        None,
        "b",
        "Codex",
    );
    assert!(plan.calls.is_empty());
    assert!(plan.notes[0].0.contains("nothing ticked"));
    // items ticked by an earlier turn count as done
    let mut later = l.clone();
    later.ticked = vec!["i-2".into()];
    let plan = plan_finished(
        &later,
        "```clickup-done\nAdd tests\nUpdate the docs\n```",
        AfterDone::default(),
        None,
        "b",
        "Codex",
    );
    assert_eq!(plan.calls.len(), 1);
    assert_eq!(
        plan.calls[0].call.path,
        "/checklist/cl-1/checklist_item/i-4"
    );
    let pr = plan_pr(&l, "https://github.com/a/b/pull/7", on_pr(&l));
    assert_eq!(pr.len(), 1, "no done status: only the link");
    assert_eq!(
        pr[0].call.body.clone().unwrap()["comment_text"],
        "Pull request: https://github.com/a/b/pull/7"
    );
    assert_eq!(
        comment_text("Codex", "b", Some(0), 0),
        "Codex finished work on this task in FoxLayers.\nBranch: b\nNo file changes."
    );
}

#[test]
fn executing_a_plan_reports_ticks_together_and_failures_alone() {
    let l = prepare(
        &detail(),
        None,
        None,
        WriteOpts {
            move_status: true,
            tick: true,
            comment: true,
            pr: false,
        },
    )
    .link;
    let plan = plan_finished(
        &l,
        "```clickup-done\nAdd tests\nUnit tests\nUpdate the docs\n```",
        on_finished(&l),
        Some(2),
        "b",
        "Claude Code",
    );
    let mut sent = Vec::new();
    let lines = execute(plan.calls, |c| {
        sent.push(c.path.clone());
        if c.path.ends_with("i-3") {
            Err("ClickUp: HTTP 500".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(sent.len(), 4, "every call tried, in order");
    assert_eq!(
        lines,
        vec![
            (
                "ClickUp DEV-12: ticked “Add tests”, “Update the docs”".to_string(),
                true
            ),
            (
                "ClickUp DEV-12: couldn't tick “Unit tests” — ClickUp: HTTP 500".to_string(),
                false
            ),
            ("ClickUp DEV-12: commented that it's done".to_string(), true),
        ]
    );
}

/// `CLICKUP_API_TOKEN=pk_… cargo test clickup_live -- --ignored --nocapture` — read-only calls.
#[test]
#[ignore]
fn clickup_live() {
    let token = std::env::var("CLICKUP_API_TOKEN").expect("set CLICKUP_API_TOKEN");
    let me = parse_user(&get(&token, "/user").unwrap()).unwrap();
    println!("me: {} ({})", me.name, me.id);
    let teams = parse_teams(&get(&token, "/team").unwrap());
    println!("workspaces: {teams:?}");
    let team = teams.first().expect("a workspace");
    let spaces = parse_spaces(&get(&token, &format!("/team/{}/space", team.id)).unwrap());
    println!("{} spaces", spaces.len());
    if let Some(sp) = spaces.first() {
        let f = get(&token, &format!("/space/{}/folder", sp.id)).unwrap();
        println!(
            "folders without lists in the answer: {:?}",
            folders_without_lists(&f)
        );
        println!(
            "lists of {}: {:?}",
            sp.name,
            load_lists(&token, &sp.id).unwrap()
        );
    }
    let q = Query {
        team: team.id.clone(),
        assignee: Some(me.id),
        ..Default::default()
    };
    let tasks = load_tasks(&token, &q).unwrap();
    println!("{} open tasks assigned to me", tasks.len());
    if let Some(t) = tasks.first() {
        let d = load_detail(&token, &t.id).unwrap();
        assert_eq!(d.task.id, t.id);
        println!(
            "{}: {} checklist item(s), {} comment(s)",
            t.key(),
            d.items().len(),
            d.comments.len()
        );
        println!("statuses: {:?}", load_statuses(&token, &t.list.id).unwrap());
    }
    assert!(get("pk_nope", "/user").unwrap_err().contains("rejected"));
}

#[test]
fn a_projects_page_shows_its_lists_and_unlinked_ones() {
    use crate::clickup::Scope;
    let mut c = Config::default();
    let here = std::path::PathBuf::from("/w/askmepagev3");
    let other = std::path::PathBuf::from("/w/shop");
    c.set_list_repo(ListRepo {
        list_id: "l-here".into(),
        repo: here.clone(),
        ..Default::default()
    });
    c.set_list_repo(ListRepo {
        list_id: "l-other".into(),
        repo: other.clone(),
        ..Default::default()
    });
    assert_eq!(c.scope("l-here", "", &here), Scope::Here);
    assert_eq!(c.scope("l-other", "", &here), Scope::Elsewhere);
    assert_eq!(
        c.scope("l-new", "s1", &here),
        Scope::Unlinked,
        "never linked: shown, can be linked"
    );
}

// ---------------------------------------------------------------------------
// The List view (listview.rs)
// ---------------------------------------------------------------------------

use super::listview::{self, Due, GroupBy, Row, Tone};

#[test]
fn parses_tags_assignees_and_comment_authors() {
    // `GET /task/{id}` as documented: tags and assignees are objects
    let t = parse_task(&json!({
        "id": "a1", "name": "x",
        "tags": [
            {"name": "bug", "tag_fg": "#800000", "tag_bg": "#800000", "creator": 107},
            {"name": "", "tag_fg": "#000", "tag_bg": "#000"}
        ],
        "assignees": [
            {"id": 183, "username": "John Doe", "color": "#827718", "initials": "JD",
             "email": "johndoe@gmail.com", "profilePicture": "https://attachments-public.clickup.com/x.jpg"},
            {"id": "184", "username": "Ann", "color": null, "initials": null, "email": "a@x", "profilePicture": null},
            {"id": 185, "username": ""}
        ]
    }));
    assert_eq!(
        t.tags,
        vec![Tag {
            name: "bug".into(),
            fg: "#800000".into(),
            bg: "#800000".into()
        }]
    );
    assert_eq!(t.assignees.len(), 2, "nameless people are left out");
    let jd = &t.assignees[0];
    assert_eq!(
        (jd.id, jd.name.as_str(), jd.color.as_str(), jd.initials()),
        (183, "John Doe", "#827718", "JD".to_string())
    );
    let ann = &t.assignees[1];
    assert_eq!(
        (ann.id, ann.initials(), ann.color.as_str()),
        (184, "A".into(), "")
    );
    assert_eq!(
        (ann.key(), jd.key()),
        ("184".to_string(), "183".to_string())
    );
    // the list endpoint's schema says strings: names only
    let t = parse_task(&json!({"id": "a2", "tags": ["infra"], "assignees": ["Mali Srisuk"]}));
    assert_eq!(t.tags[0].name, "infra");
    assert_eq!(t.assignees[0].initials(), "MS");
    assert_eq!(t.assignees[0].key(), "mali srisuk");
    // comment authors keep their initials / colour (avatars)
    let c = parse_comments(&comments_json());
    assert_eq!((c[1].initials.as_str(), c[1].color.as_str()), ("A", "#000"));
    assert_eq!(c[0].initials, "", "not sent: the avatar uses the name");
}

#[test]
fn initials_from_names() {
    assert_eq!(initials_of("Mali Srisuk"), "MS");
    assert_eq!(initials_of("mali"), "M");
    assert_eq!(initials_of("john.doe"), "JD");
    assert_eq!(initials_of("Ann van der Berg"), "AB");
    assert_eq!(initials_of("  "), "?");
    assert_eq!(initials_of("เอก ใจดี"), "อจ", "Thai leading vowels skipped");
    assert_eq!(initials_of("สมชาย"), "ส");
    let a = Assignee {
        name: "x".into(),
        initials: "abc".into(),
        ..Default::default()
    };
    assert_eq!(a.initials(), "AB", "ClickUp's own, two letters at most");
}

fn st(name: &str, kind: &str, order: i64) -> Status {
    Status {
        name: name.into(),
        color: "#4194f6".into(),
        kind: kind.into(),
        order,
    }
}

fn person(id: u64, name: &str) -> Assignee {
    Assignee {
        id,
        name: name.into(),
        ..Default::default()
    }
}

fn lt(id: &str, name: &str, status: Status) -> Task {
    Task {
        id: id.into(),
        name: name.into(),
        status,
        list: Place {
            id: "l1".into(),
            name: "Sprint".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn labels(gs: &[listview::Group]) -> Vec<&str> {
    gs.iter().map(|g| g.label.as_str()).collect()
}

#[test]
fn groups_by_status_in_clickups_order() {
    let tasks = vec![
        lt("1", "a", st("complete", "closed", 4)),
        lt("2", "b", st("review", "custom", 2)),
        lt("3", "c", st("to do", "open", 0)),
        lt("4", "d", st("in progress", "custom", 1)),
        lt("5", "e", st("To Do", "open", 0)),
        lt("6", "f", st("shipped", "done", 3)),
        // another List: same name, a different order → still one group
        lt("7", "g", st("review", "custom", 7)),
    ];
    let gs = listview::group_tasks(&tasks, GroupBy::Status, None);
    assert_eq!(
        labels(&gs),
        vec!["to do", "in progress", "review", "shipped", "complete"]
    );
    let todo: Vec<usize> = gs[0].rows.iter().map(|r| r.0).collect();
    assert_eq!(
        todo,
        vec![2, 4],
        "names match case-insensitively, load order kept"
    );
    assert_eq!(gs[2].count(), 2);
    assert!(!gs[0].finished && !gs[2].finished);
    assert!(
        gs[3].finished && gs[4].finished,
        "done / closed start folded"
    );
    assert_eq!(gs[0].tone, Tone::Status("#4194f6".into()));
    // kind beats a stray order index: open first, closed last
    let odd = vec![
        lt("1", "a", st("closed", "closed", 0)),
        lt("2", "b", st("open", "open", 9)),
    ];
    let gs = listview::group_tasks(&odd, GroupBy::Status, None);
    assert_eq!(labels(&gs), vec!["open", "closed"]);
    assert!(listview::group_tasks(&[], GroupBy::Status, None).is_empty());
}

#[test]
fn groups_by_priority_list_assignee_and_none() {
    let mut tasks = vec![
        lt("1", "a", st("to do", "open", 0)),
        lt("2", "b", st("to do", "open", 0)),
        lt("3", "c", st("to do", "open", 0)),
        lt("4", "d", st("to do", "open", 0)),
    ];
    tasks[0].priority = 3;
    tasks[1].priority = 0;
    tasks[2].priority = 1;
    tasks[3].priority = 3;
    let gs = listview::group_tasks(&tasks, GroupBy::Priority, None);
    assert_eq!(labels(&gs), vec!["Urgent", "Normal", "No priority"]);
    assert_eq!(gs[1].count(), 2);
    // lists by name
    tasks[1].list = Place {
        id: "l0".into(),
        name: "Bugs".into(),
        ..Default::default()
    };
    let gs = listview::group_tasks(&tasks, GroupBy::List, None);
    assert_eq!(labels(&gs), vec!["Bugs", "Sprint"]);
    // people: me first, the rest by name, "Unassigned" last; a shared task is in both
    tasks[0].assignees = vec![person(2, "Zed"), person(1, "Mali")];
    tasks[1].assignees = vec![person(3, "Ann")];
    tasks[2].assignees = vec![person(1, "Mali")];
    let gs = listview::group_tasks(&tasks, GroupBy::Assignee, Some("mali"));
    assert_eq!(labels(&gs), vec!["Mali", "Ann", "Zed", "Unassigned"]);
    let mine: Vec<usize> = gs[0].rows.iter().map(|r| r.0).collect();
    assert_eq!(mine, vec![0, 2]);
    assert!(matches!(&gs[0].tone, Tone::Person(a) if a.id == 1));
    // none: one group, no prefix taken out
    let gs = listview::group_tasks(&tasks, GroupBy::None, None);
    assert_eq!(gs.len(), 1);
    assert_eq!(gs[0].count(), 4);
    for g in GroupBy::ALL {
        assert_eq!(GroupBy::from_key(g.key()), g);
    }
    assert_eq!(GroupBy::from_key(""), GroupBy::Status);
    assert_eq!(GroupBy::from_key("later-version"), GroupBy::Status);
}

#[test]
fn subtasks_sit_under_their_parent_in_the_same_group() {
    let todo = st("to do", "open", 0);
    let doing = st("in progress", "custom", 1);
    let mut tasks = vec![
        lt("p", "parent", todo.clone()),
        lt("x", "other", todo.clone()),
        lt("c1", "child one", todo.clone()),
        lt("c2", "child two", doing.clone()),
        lt("g", "grandchild", todo.clone()),
        lt("o", "orphan", todo.clone()),
    ];
    tasks[2].parent = Some("p".into());
    tasks[3].parent = Some("p".into());
    tasks[4].parent = Some("c1".into());
    tasks[5].parent = Some("not-loaded".into());
    let gs = listview::group_tasks(&tasks, GroupBy::Status, None);
    assert_eq!(
        gs[0].rows,
        vec![(0, 0), (2, 1), (4, 2), (1, 0), (5, 0)],
        "child + grandchild under the parent; an orphan stays at the top"
    );
    assert_eq!(
        gs[1].rows,
        vec![(3, 0)],
        "parent in another group: top level"
    );
    let counts = listview::subtask_counts(&tasks);
    assert_eq!(counts.get("p"), Some(&2));
    assert_eq!(counts.get("c1"), Some(&1));
    assert_eq!(counts.get("x"), None);
    // a parent loop doesn't lose anyone
    let mut loopy = vec![lt("a", "a", todo.clone()), lt("b", "b", todo)];
    loopy[0].parent = Some("b".into());
    loopy[1].parent = Some("a".into());
    let rows = listview::nest(&loopy, &[0, 1]);
    assert_eq!(rows.len(), 2);
    // deep chains stop indenting at MAX_DEPTH
    let mut chain: Vec<Task> = (0..6)
        .map(|i| lt(&format!("t{i}"), "t", st("to do", "open", 0)))
        .collect();
    for (i, t) in chain.iter_mut().enumerate().skip(1) {
        t.parent = Some(format!("t{}", i - 1));
    }
    let rows = listview::nest(&chain, &[0, 1, 2, 3, 4, 5]);
    let depths: Vec<u8> = rows.iter().map(|r| r.1).collect();
    assert_eq!(depths, vec![0, 1, 2, 3, 3, 3]);
}

#[test]
fn a_prefix_every_task_of_a_group_shares_is_shown_once() {
    use listview::{bracket_prefix, shared_prefix, strip_prefix};
    assert_eq!(
        bracket_prefix("  [Askmepages Lite] Fix login"),
        Some("[Askmepages Lite]")
    );
    assert_eq!(bracket_prefix("Fix [this]"), None);
    assert_eq!(bracket_prefix("[] empty"), None);
    assert_eq!(bracket_prefix("[no end"), None);
    let names = [
        "[Askmepages Lite] Fix login",
        "[Askmepages Lite] - หน้าตั้งค่า",
        "[Askmepages Lite]: Export",
    ];
    assert_eq!(
        shared_prefix(names.iter().copied()).as_deref(),
        Some("[Askmepages Lite]")
    );
    assert_eq!(strip_prefix(names[0], "[Askmepages Lite]"), "Fix login");
    assert_eq!(strip_prefix(names[1], "[Askmepages Lite]"), "หน้าตั้งค่า");
    assert_eq!(strip_prefix(names[2], "[Askmepages Lite]"), "Export");
    assert_eq!(strip_prefix("Other", "[Askmepages Lite]"), "Other");
    assert_eq!(
        strip_prefix("[Askmepages Lite]", "[Askmepages Lite]"),
        "[Askmepages Lite]",
        "nothing would be left: kept whole"
    );
    // not every task / a single task / a bare prefix: nothing shared
    assert_eq!(shared_prefix(["[A] one", "two"]), None);
    assert_eq!(shared_prefix(["[A] one", "[B] two"]), None);
    assert_eq!(shared_prefix(["[A] one"]), None);
    assert_eq!(shared_prefix(["[A] one", "[A]"]), None);
    assert_eq!(shared_prefix(Vec::<&str>::new()), None);
    // in groups
    let todo = st("to do", "open", 0);
    let tasks = vec![
        lt("1", "[Lite] a", todo.clone()),
        lt("2", "[Lite] b", todo.clone()),
        lt("3", "[Lite] c", st("review", "custom", 2)),
        lt("4", "plain", st("review", "custom", 2)),
    ];
    let gs = listview::group_tasks(&tasks, GroupBy::Status, None);
    assert_eq!(gs[0].prefix.as_deref(), Some("[Lite]"));
    assert_eq!(gs[1].prefix, None);
    assert_eq!(
        listview::group_tasks(&tasks[..2], GroupBy::None, None)[0].prefix,
        None,
        "no header to show it in"
    );
}

#[test]
fn rows_flatten_with_folded_groups() {
    let tasks = vec![
        lt("1", "a", st("to do", "open", 0)),
        lt("2", "b", st("to do", "open", 0)),
        lt("3", "c", st("complete", "closed", 5)),
    ];
    let gs = listview::group_tasks(&tasks, GroupBy::Status, None);
    let rows = listview::flatten(&gs, true, |g| g.finished);
    assert_eq!(
        rows,
        vec![
            Row::Header(0),
            Row::Task {
                group: 0,
                task: 0,
                depth: 0
            },
            Row::Task {
                group: 0,
                task: 1,
                depth: 0
            },
            Row::Header(1),
        ]
    );
    let rows = listview::flatten(&gs, true, |_| false);
    assert_eq!(rows.len(), 5);
    let rows = listview::flatten(&gs, false, |_| true);
    assert_eq!(rows.len(), 3, "no headers: nothing folds");
    assert!(rows.iter().all(|r| matches!(r, Row::Task { .. })));
}

#[test]
fn due_dates_read_relative() {
    let d = |y, m, day| chrono::NaiveDate::from_ymd_opt(y, m, day).unwrap();
    let today = d(2026, 12, 9);
    assert_eq!(
        listview::due_label(today, today),
        ("today".into(), Due::Today)
    );
    assert_eq!(
        listview::due_label(d(2026, 12, 10), today),
        ("tomorrow".into(), Due::Later)
    );
    assert_eq!(
        listview::due_label(d(2026, 12, 8), today),
        ("yesterday".into(), Due::Overdue)
    );
    assert_eq!(
        listview::due_label(d(2026, 12, 11), today),
        ("Dec 11".into(), Due::Later)
    );
    assert_eq!(
        listview::due_label(d(2026, 11, 30), today),
        ("Nov 30".into(), Due::Overdue)
    );
    assert_eq!(
        listview::due_label(d(2027, 1, 4), today),
        ("Jan 4, 2027".into(), Due::Later)
    );
    assert_eq!(
        listview::due_label(d(2025, 12, 31), today),
        ("Dec 31, 2025".into(), Due::Overdue)
    );
    assert!(listview::due_of(1508369194377).is_some());
}

#[test]
fn columns_give_way_on_narrow_widths() {
    let lead = listview::lead(60.0);
    let wide = listview::columns(1600.0, lead, true);
    assert!(wide.list > 0.0 && wide.prio_label && wide.names);
    let no_list = listview::columns(1600.0, lead, false);
    assert_eq!(no_list.list, 0.0, "one List shown: no List column");
    assert!(no_list.prio_label && no_list.names);
    // narrower and narrower: List, then priority labels, then names go
    let mut w = 1600.0;
    let mut seen = Vec::new();
    while w > 300.0 {
        let c = listview::columns(w, lead, true);
        let step = (c.list > 0.0, c.prio_label, c.names);
        if seen.last() != Some(&step) {
            seen.push(step);
        }
        w -= 10.0;
    }
    assert_eq!(
        seen,
        vec![
            (true, true, true),
            (false, true, true),
            (false, false, true),
            (false, false, false),
        ]
    );
    // the columns end at the row's right edge and leave the name its room
    let c = listview::columns(1000.0, lead, true);
    let xs = c.xs(1000.0);
    assert!(xs.name_right < xs.assignee);
    assert!(xs.assignee < xs.due && xs.due < xs.priority && xs.priority <= xs.list);
    assert!(xs.name_right - lead >= listview::NAME_MIN - 10.0);
    assert!((xs.assignee + c.width() - 1000.0).abs() < 0.01);
}

#[test]
fn saved_config_without_the_list_view_fields_still_loads() {
    let old = r#"{"account": "Mali", "team": "9001", "lists": [], "spaces": [],
        "statuses": [["l1", "in progress"]], "move_status": false, "tick": true, "comment": true}"#;
    let c: Config = serde_json::from_str(old).unwrap();
    assert_eq!(c.group_by, "");
    assert_eq!(GroupBy::from_key(&c.group_by), GroupBy::Status);
    assert!(!c.move_status);
    let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back, c);
}

// ---------------------------------------------------------------------------
// When it's done: status, pull request, branches (work.rs)
// ---------------------------------------------------------------------------

fn flow() -> Vec<Status> {
    vec![
        status("to do", "open", 0),
        status("dev in progress", "custom", 1),
        status("review", "custom", 2),
        status("ready to test", "custom", 3),
        status("complete", "closed", 4),
    ]
}

#[test]
fn picks_the_done_status_and_never_moves_backwards() {
    let st = flow();
    let todo = st[0].clone();
    assert_eq!(choose_done(&st).map(|s| s.name.as_str()), Some("review"));
    let no_review = vec![st[0].clone(), st[1].clone(), st[3].clone(), st[4].clone()];
    assert_eq!(
        choose_done(&no_review).map(|s| s.name.as_str()),
        Some("ready to test")
    );
    assert_eq!(
        choose_done(&[st[0].clone(), st[4].clone()]),
        None,
        "no match: don't move"
    );
    assert_eq!(
        choose_done(&[status("QA / Testing", "custom", 1)]).map(|s| s.name.as_str()),
        Some("QA / Testing")
    );
    // remembered for the List, else the guess
    assert_eq!(
        done_target(&todo, Some("dev in progress"), &st, Some("Ready to Test")).as_deref(),
        Some("ready to test")
    );
    assert_eq!(
        done_target(&todo, Some("dev in progress"), &st, None).as_deref(),
        Some("review")
    );
    assert_eq!(done_target(&todo, None, &st, Some("")), None, "don't move");
    // never backwards: not before the task's status, nor before the start status
    let testing = st[3].clone();
    assert_eq!(done_target(&testing, None, &st, Some("review")), None);
    assert_eq!(
        done_target(&testing, None, &st, Some("ready to test")),
        None
    );
    assert_eq!(
        done_target(&todo, Some("ready to test"), &st, Some("review")),
        None,
        "it starts further along"
    );
    assert_eq!(
        done_target(&testing, None, &st, Some("complete")).as_deref(),
        Some("complete")
    );
    // finished tasks stay; a removed status isn't guessed at
    assert_eq!(done_target(&st[4], None, &st, Some("ready to test")), None);
    assert_eq!(done_target(&todo, None, &st, Some("gone")), None);
    // statuses not read: the remembered name is trusted
    assert_eq!(
        done_target(&todo, None, &[], Some("ready to test")).as_deref(),
        Some("ready to test")
    );
    assert_eq!(done_target(&todo, None, &[], None), None);
}

fn link(id: &str, pr: bool) -> Link {
    Link {
        id: id.into(),
        key: format!("DEV-{id}"),
        name: format!("Task {id}"),
        url: task_url(id),
        comment: true,
        tick: true,
        done_to: "ready to test".into(),
        pr,
        ..Default::default()
    }
}

/// The calls a plan makes, as "METHOD path".
fn paths(planned: &[Planned]) -> Vec<String> {
    planned
        .iter()
        .map(|p| format!("{} {}", p.call.method, p.call.path))
        .collect()
}

#[test]
fn after_done_without_a_pull_request() {
    let mut l = link("a", false);
    l.items = vec![item("i-1", "Add tests", false)];
    let after = on_finished(&l);
    assert_eq!(
        after,
        AfterDone {
            comment: true,
            move_done: true
        }
    );
    let plan = plan_finished(
        &l,
        "```clickup-done\nAdd tests\n```",
        after,
        Some(2),
        "b",
        "Codex",
    );
    assert_eq!(
        paths(&plan.calls),
        [
            "PUT /checklist/cl-1/checklist_item/i-1",
            "PUT /task/a",
            "POST /task/a/comment"
        ],
        "ticks, then the done status, then the comment"
    );
    assert_eq!(
        plan.calls[1].call.body,
        Some(json!({"status": "ready to test"}))
    );
    // once: a second good turn neither moves nor comments again
    let mut again = l.clone();
    again.commented = true;
    again.done_moved = true;
    again.state = LinkState::Done;
    assert_eq!(on_finished(&again), AfterDone::default());
    // a pull request opened later (by hand): its link only
    assert_eq!(
        on_pr(&again),
        AfterDone {
            comment: true,
            move_done: false
        }
    );
    // nothing allowed: nothing planned
    let mut quiet = link("q", false);
    quiet.comment = false;
    quiet.done_to.clear();
    assert_eq!(on_finished(&quiet), AfterDone::default());
    assert!(plan_done(&quiet).is_none());
}

#[test]
fn after_done_with_a_pull_request() {
    let mut l = link("a", true);
    l.items = vec![item("i-1", "Add tests", false)];
    // the turn: ticks only
    let after = on_finished(&l);
    assert_eq!(after, AfterDone::default());
    let plan = plan_finished(&l, "```clickup-done\nAdd tests\n```", after, None, "b", "x");
    assert_eq!(
        paths(&plan.calls),
        ["PUT /checklist/cl-1/checklist_item/i-1"]
    );
    // the pull request: done status, then its link
    l.state = LinkState::Done;
    let after = on_pr(&l);
    assert_eq!(
        after,
        AfterDone {
            comment: true,
            move_done: true
        }
    );
    let calls = plan_pr(&l, "https://github.com/o/r/pull/3", after);
    assert_eq!(paths(&calls), ["PUT /task/a", "POST /task/a/comment"]);
    assert_eq!(
        calls[1].call.body.clone().unwrap()["comment_text"],
        "Pull request: https://github.com/o/r/pull/3"
    );
    // a task whose turn failed, was stopped or never ran isn't moved — the link still comes
    for state in [LinkState::Failed, LinkState::Working, LinkState::Waiting] {
        let mut f = l.clone();
        f.state = state;
        assert_eq!(
            on_pr(&f),
            AfterDone {
                comment: true,
                move_done: false
            },
            "{state:?}"
        );
    }
    // once
    let mut done = l.clone();
    done.done_moved = true;
    done.pr_commented = true;
    assert_eq!(on_pr(&done), AfterDone::default());
    assert!(plan_pr(&done, "u", on_pr(&done)).is_empty());
}

/// One by one, three tasks, the second fails: with a pull request nothing moves (the PR waits
/// for the last step); without one, only the task that went well moves.
#[test]
fn a_failed_step_moves_nothing_in_either_mode() {
    for pr in [true, false] {
        let mut links = vec![link("1", pr), link("2", pr), link("3", pr)];
        let mut moved: Vec<String> = Vec::new();
        // step 1 goes well
        let a = on_finished(&links[0]);
        links[0].state = LinkState::Done;
        links[0].done_moved |= a.move_done;
        if a.move_done {
            moved.push(links[0].id.clone());
        }
        // step 2 fails: no Finished report at all; step 3 never runs
        links[1].state = LinkState::Failed;
        if pr {
            // no pull request is opened while a step waits; even one opened by hand moves
            // only the task that went well
            for l in &links {
                if on_pr(l).move_done {
                    moved.push(l.id.clone());
                }
            }
        }
        assert_eq!(moved, ["1"], "pr: {pr}");
    }
}

#[test]
fn branches_to_start_from_and_open_the_pull_request_into() {
    let b =
        |local: &[&str], remote: &[&str], current: Option<&str>, default: Option<&str>| Branches {
            local: local.iter().map(|x| x.to_string()).collect(),
            remote: remote.iter().map(|x| x.to_string()).collect(),
            current: current.map(String::from),
            default: default.map(String::from),
        };
    // develop, even when the checkout is a feature branch
    let full = b(
        &["develop", "feature/core", "main"],
        &["origin/develop", "origin/main", "origin/release/1.4"],
        Some("feature/core"),
        Some("main"),
    );
    assert_eq!(full.start_default().as_deref(), Some("develop"));
    assert_eq!(full.pr_default().as_deref(), Some("develop"));
    assert_eq!(
        full.start_choices(),
        ["develop", "feature/core", "main", "origin/release/1.4"]
    );
    assert_eq!(
        full.pr_choices(),
        ["develop", "feature/core", "main", "release/1.4"]
    );
    // develop only on the remote: start from origin/develop, PR into develop
    let remote_only = b(
        &["main"],
        &["origin/develop", "origin/main"],
        Some("main"),
        Some("main"),
    );
    assert_eq!(
        remote_only.start_default().as_deref(),
        Some("origin/develop")
    );
    assert_eq!(remote_only.pr_default().as_deref(), Some("develop"));
    // no develop: the default branch
    let no_dev = b(
        &["main", "feature/x"],
        &["origin/main"],
        Some("feature/x"),
        Some("main"),
    );
    assert_eq!(no_dev.start_default().as_deref(), Some("main"));
    assert_eq!(no_dev.pr_default().as_deref(), Some("main"));
    // no default either: the current branch
    let bare = b(&["feature/core"], &[], Some("feature/core"), None);
    assert_eq!(bare.start_default().as_deref(), Some("feature/core"));
    assert_eq!(bare.pr_default().as_deref(), Some("feature/core"));
    assert_eq!(Branches::default().start_default(), None);
    // a remembered branch while it's still there, else the default
    let choices = full.pr_choices();
    assert_eq!(
        chosen("release/1.4", Some(&choices), full.pr_default()),
        "release/1.4"
    );
    assert_eq!(chosen("gone", Some(&choices), full.pr_default()), "develop");
    assert_eq!(chosen("", Some(&choices), full.pr_default()), "develop");
    assert_eq!(chosen("mine", None, None), "mine", "branches not read yet");
    assert_eq!(chosen("", None, None), "");
}

#[test]
fn pull_request_title_and_body_name_every_task() {
    let one = vec![link("z9ba4yucqt", true)];
    assert_eq!(pr_title(&one), "Task z9ba4yucqt");
    let two = vec![link("a", true), link("b", true)];
    assert_eq!(pr_title(&two), "ClickUp: 2 tasks (DEV-a, DEV-b)");
    let mut five: Vec<Link> = ["z9ba4yucqt", "b", "c", "d", "e"]
        .iter()
        .map(|i| link(i, true))
        .collect();
    five[0].key = "#z9ba4yucqt".into();
    assert_eq!(pr_title(&five), "ClickUp: 5 tasks (#z9ba4yucqt …)");
    let body = pr_body(
        &two,
        "Done: limits per key.\n```clickup-done\nAdd tests\n```\nAll green.",
        "Claude Code",
    );
    assert_eq!(
        body,
        "ClickUp tasks:\n- [Task a](https://app.clickup.com/t/a) (DEV-a)\n- [Task b](https://app.clickup.com/t/b) (DEV-b)\n\n## Summary\nDone: limits per key.\nAll green.\n\n_Opened by FoxLayers when Claude Code finished._"
    );
    let body = pr_body(&one, "", "Codex");
    assert!(body.starts_with("ClickUp task:\n- [Task z9ba4yucqt]"));
    assert!(!body.contains("## Summary"));
    assert_eq!(strip_done_block("a\n~~~clickup-done\nx\n~~~\nb"), "a\nb");
    assert_eq!(strip_done_block("no block"), "no block");
}

#[test]
fn start_bar_choices_are_remembered_per_list_and_project() {
    let mut c = Config::default();
    assert_eq!(c.done_status_for("l1"), None);
    c.set_done_status("l1", "ready to test");
    c.set_done_status("l1", "review");
    c.set_done_status("l2", "");
    assert_eq!(c.done_status_for("l1"), Some("review"));
    assert_eq!(c.done_status_for("l2"), Some(""), "don't move, on purpose");
    let repo = std::path::Path::new("/w/askme");
    let p = c.prefs(repo);
    assert_eq!(p.repo, repo);
    assert!(!p.pr && !p.draft && p.start.is_empty() && p.pr_base.is_empty());
    c.set_prefs(ProjectPrefs {
        repo: repo.into(),
        start: "develop".into(),
        pr: true,
        pr_base: "develop".into(),
        draft: false,
        ..Default::default()
    });
    c.set_prefs(ProjectPrefs {
        pr_base: "main".into(),
        ..c.prefs(repo)
    });
    // "Work right on develop", "Merge into release" + Push
    c.set_prefs(ProjectPrefs {
        direct: true,
        merge: true,
        merge_into: "release".into(),
        merge_push: true,
        ..c.prefs(repo)
    });
    let p = c.prefs(repo);
    assert!(p.direct && p.merge && p.merge_push && p.merge_into == "release");
    assert_eq!(c.projects.len(), 1);
    assert_eq!(
        (c.prefs(repo).pr_base.as_str(), c.prefs(repo).pr),
        ("main", true)
    );
    let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back, c);
    // saved by the version before: no done statuses, no project choices
    let old: Config =
        serde_json::from_str(r#"{"account": "Mali", "projects": [{"repo": "/w/x"}]}"#).unwrap();
    assert!(old.done_statuses.is_empty());
    assert!(!old.projects[0].pr && old.projects[0].pr_base.is_empty());
    assert!(!old.projects[0].direct && !old.projects[0].merge && !old.projects[0].merge_push);
    // a Link saved before (no done status / PR fields) loads too
    let l: Link = serde_json::from_str(r#"{"id": "a", "key": "DEV-1", "comment": true}"#).unwrap();
    assert!(l.done_to.is_empty() && !l.pr && !l.done_moved);
    assert!(!on_finished(&l).move_done);
}

#[test]
fn each_project_page_keeps_its_own_filters() {
    let ctx = egui::Context::default();
    let mut c = ClickUp::new(&ctx, Config::default());
    let a = std::path::PathBuf::from("/w/askmepagev3");
    let b = std::path::PathBuf::from("/w/game-01-lotto");
    // a: picks a Space + List, everyone, every status
    c.set_project(Some(a.clone()));
    c.filter.space = Some("s-ask".into());
    c.filter.list = Some("l-tester".into());
    c.filter.mine = false;
    c.filter.status = StatusFilter::All;
    // b starts fresh (not a's filters)
    c.set_project(Some(b.clone()));
    assert_eq!(c.filter, Filter::default());
    c.filter.space = Some("s-lotto".into());
    // back to a: its own filters again; b's are remembered too
    c.set_project(Some(a.clone()));
    assert_eq!(c.filter.space.as_deref(), Some("s-ask"));
    assert_eq!(c.filter.list.as_deref(), Some("l-tester"));
    assert!(!c.filter.mine);
    c.set_project(None);
    assert_eq!(c.filter, Filter::default(), "Inbox / Home has its own");
    c.set_project(Some(b.clone()));
    assert_eq!(c.filter.space.as_deref(), Some("s-lotto"));
    // saved with the config (and loaded back)
    let saved = c.config_to_save();
    let json = serde_json::to_string(&saved).unwrap();
    let back: Config = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back.filter_for(&a.display().to_string())
            .unwrap()
            .list
            .as_deref(),
        Some("l-tester")
    );
    assert_eq!(
        back.filter_for(&b.display().to_string())
            .unwrap()
            .space
            .as_deref(),
        Some("s-lotto")
    );
}

#[test]
fn a_new_project_page_starts_in_its_linked_space() {
    let mut cfg = Config::default();
    let p = std::path::PathBuf::from("/w/askmepagev3");
    cfg.set_list_repo(ListRepo {
        list_id: "l-tester".into(),
        space_id: "s-ask".into(),
        repo: p.clone(),
        ..Default::default()
    });
    let f = cfg.default_filter(&p);
    assert_eq!(f.space.as_deref(), Some("s-ask"));
    assert_eq!(f.list.as_deref(), Some("l-tester"), "its only List");
    assert_eq!(
        cfg.default_filter(std::path::Path::new("/w/other")),
        Filter::default()
    );
    // older saved configs (no `filters`) still load
    let old: Config = serde_json::from_str(r#"{"account":"Krabi","lists":[]}"#).unwrap();
    assert!(old.filters.is_empty());
}

#[test]
fn each_project_remembers_its_own_start_choices() {
    let ctx = egui::Context::default();
    let mut c = ClickUp::new(&ctx, Config::default());
    let a = std::path::PathBuf::from("/w/askmepagev3");
    let b = std::path::PathBuf::from("/w/game-01-lotto");
    // nothing picked yet: the defaults, and no agent (the start bar falls back to the last one)
    assert_eq!(c.bar_agent(std::slice::from_ref(&a)), (None, None));
    let w = c.bar_write(std::slice::from_ref(&a));
    assert!(w.move_status && w.tick && w.comment && !w.pr);
    // a: Codex on gpt-5, don't move the status, no comment
    c.set_bar_agent(std::slice::from_ref(&a), AgentKind::Codex, "gpt-5".into());
    c.set_write(std::slice::from_ref(&a), Write::Move, false);
    c.set_write(std::slice::from_ref(&a), Write::Comment, false);
    // b: Claude on Opus, everything on
    c.set_bar_agent(
        std::slice::from_ref(&b),
        AgentKind::Claude,
        "claude-opus-5-5".into(),
    );
    assert_eq!(
        c.bar_agent(std::slice::from_ref(&a)),
        (Some(AgentKind::Codex), Some("gpt-5".into()))
    );
    assert_eq!(
        c.bar_agent(std::slice::from_ref(&b)),
        (Some(AgentKind::Claude), Some("claude-opus-5-5".into()))
    );
    let wa = c.cfg.write_opts(&a);
    assert!(!wa.move_status && wa.tick && !wa.comment);
    let wb = c.cfg.write_opts(&b);
    assert!(
        wb.move_status && wb.tick && wb.comment,
        "b keeps the defaults"
    );
    assert!(
        c.cfg.move_status && c.cfg.comment,
        "a project's choice doesn't change the defaults"
    );
    // a default changed in Settings reaches projects that never picked their own
    c.cfg.tick = false;
    assert!(!c.cfg.write_opts(&b).tick && !c.cfg.write_opts(&a).tick);
    c.set_write(std::slice::from_ref(&a), Write::Tick, true);
    assert!(c.cfg.write_opts(&a).tick && !c.cfg.write_opts(&b).tick);
    // no project (Home, nothing mapped): this session's agent and the defaults
    c.set_bar_agent(&[], AgentKind::Codex, String::new());
    assert_eq!(
        c.bar_agent(&[]),
        (Some(AgentKind::Codex), Some(String::new()))
    );
    c.set_write(&[], Write::Comment, false);
    assert!(!c.cfg.comment && !c.cfg.write_opts(&b).comment);
    // saved and loaded back; an older saved project (no such fields) still loads
    let json = serde_json::to_string(&c.config_to_save()).unwrap();
    let back: Config = serde_json::from_str(&json).unwrap();
    assert_eq!(back.prefs(&a).agent, Some(AgentKind::Codex));
    assert_eq!(back.prefs(&a).move_status, Some(false));
    let old: ProjectPrefs =
        serde_json::from_str(r#"{"repo": "/w/x", "start": "develop", "pr": true}"#).unwrap();
    assert_eq!((old.agent, old.move_status, old.tick), (None, None, None));
}

/// Watched Lists belong to projects through their links: alerts are told per project, and a
/// List watched before its space was known learns it.
#[test]
fn watch_alerts_are_told_per_project() {
    let ctx = egui::Context::default();
    let mut cfg = Config::default();
    cfg.set_list_repo(ListRepo {
        list_id: "l1".into(),
        list: "Sprint 12".into(),
        space_id: "s1".into(),
        space: "Engineering".into(),
        repo: "/w/askmepagev2".into(),
    });
    cfg.spaces.push(SpaceRepo {
        space_id: "s2".into(),
        space: "Mobile".into(),
        repo: "/w/sportbook".into(),
    });
    let c = ClickUp::new(&ctx, cfg);
    let a = |list: &str, space: &str| watch::Alert {
        task: format!("t-{list}"),
        list_id: list.into(),
        space: space.into(),
        ..Default::default()
    };
    let groups = c.by_project(vec![
        a("l9", ""),
        a("l1", "s1"),
        a("l3", "s2"),
        a("l1", "s1"),
    ]);
    let shape: Vec<(Option<String>, usize)> = groups
        .iter()
        .map(|(r, v)| (r.as_deref().map(folder_name), v.len()))
        .collect();
    assert_eq!(
        shape,
        [
            (Some("askmepagev2".to_string()), 2),
            (Some("sportbook".to_string()), 1),
            (None, 1)
        ],
        "projects first, unlinked Lists last"
    );
    // the List's space is kept, so a space link finds its project
    let mut w = watch::Watch::default();
    w.set("l3", "Bugs", "", true, 1);
    w.set("l3", "Bugs", "s2", true, 2);
    assert_eq!(w.lists[0].space, "s2");
    assert_eq!(w.lists[0].since, 1, "still watched since the first time");
    assert_eq!(
        c.watch_project(&w.lists[0]).map(|p| folder_name(p)),
        Some("sportbook".into())
    );
    // saved before Lists had a space: loads
    let old: watch::WatchList = serde_json::from_str(r#"{"id": "l1", "name": "Bugs"}"#).unwrap();
    assert!(old.space.is_empty());
}

#[test]
fn the_task_window_grows_when_its_task_arrives() {
    // opened while the task is still loading (one line), then the task arrives: the window must
    // grow to fit it — an egui Area lays its content out in last frame's size, which once kept
    // the scroll area at its 64 pt minimum
    let ctx = egui::Context::default();
    let mut c = ClickUp::new(&ctx, Config::default());
    let repos = vec![(
        std::path::PathBuf::from("/w/shop-api"),
        "shop-api".to_string(),
    )];
    c.demo("detail", &repos);
    let id = c.selected.clone().expect("the demo opens a task");
    let done = c
        .details
        .insert(id.clone(), Load::Busy)
        .expect("its details");
    let frame = |c: &mut ClickUp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| c.detail_popup(ui.ctx(), &repos))
            .drop_without_applying_deltas();
        ctx.memory(|m| m.area_rect(egui::Id::unique("clickup_task_popup")))
            .expect("the window is shown")
    };
    for _ in 0..3 {
        frame(&mut c);
    }
    let loading = frame(&mut c).height();
    c.details.insert(id, done);
    for _ in 0..3 {
        frame(&mut c);
    }
    let shown = frame(&mut c).height();
    assert!(
        shown > loading + 300.0,
        "loading {loading} pt, then {shown} pt with the task in it"
    );
}
