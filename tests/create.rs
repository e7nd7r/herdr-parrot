//! `create`, driven by a real MCP client against a stub Herdr.

mod common;
mod support;

use std::{
    cell::RefCell,
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    sync::Once,
    time::Duration,
};

use common::{
    NAME_RULE, REFUSED, Stub, UNCONFIRMED, assert_answers_within_its_deadline,
    assert_only_one_succeeded, assert_refuses_unknown_inputs, assert_says, assert_schema, call,
    call_at_once, garbled, new_ids, running, said, with,
};
use herdr_parrot::{Parrot, herdr::HerdrClient};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use support::fake_herdr::Reply;
use tokio::{task::JoinHandle, time::Instant};

const OUTSIDE: &str = "I can't use that folder; it's outside the ones Parrot may open things in.";

fn new_workspace(stub: &Stub, changes: Value) -> Value {
    let base = json!({ "kind": "workspace", "name": "blog", "path": stub.folder("blog") });
    with(base, changes)
}

fn new_tab(changes: Value) -> Value {
    let base = json!({ "kind": "tab", "name": "checks", "workspace": "pergamini" });
    with(base, changes)
}

fn new_pane(changes: Value) -> Value {
    let base = json!({
        "kind": "pane", "name": "shell", "workspace": "pergamini", "in_kind": "pane", "in": "api"
    });
    with(base, changes)
}

// What is sent

#[tokio::test]
async fn a_new_workspace_gives_its_name_to_its_first_tab_and_pane() {
    let stub = Stub::willing();
    let result = stub.call("create", new_workspace(&stub, json!({}))).await;
    assert_says(&result, "Created workspace blog.", false);
    let new = new_ids("workspace.create");
    stub.assert_sent([
        (
            "workspace.create",
            json!({ "cwd": stub.folder("blog"), "label": "blog", "focus": false }),
        ),
        ("tab.rename", json!({ "tab_id": new.tab, "label": "blog" })),
        (
            "pane.rename",
            json!({ "pane_id": new.pane, "label": "blog" }),
        ),
    ]);
}

#[tokio::test]
async fn a_new_tab_starts_in_its_workspaces_folder_and_names_its_first_pane() {
    for (pane_name, label) in [(Value::Null, "checks"), (json!("watcher"), "watcher")] {
        let stub = Stub::willing();
        let arguments = new_tab(json!({ "pane_name": pane_name }));
        let result = stub.call("create", arguments).await;
        assert_says(&result, "Created tab checks in pergamini.", false);
        stub.assert_sent([
            (
                "tab.create",
                json!({
                    "workspace_id": "w1", "cwd": stub.folder("pergamini"), "label": "checks",
                    "focus": false
                }),
            ),
            (
                "pane.rename",
                json!({ "pane_id": new_ids("tab.create").pane, "label": label }),
            ),
        ]);
    }
}

#[tokio::test]
async fn a_new_pane_splits_the_pane_or_the_last_pane_of_the_tab() {
    // Both a tab and a pane are called tests. The tab's last pane is w1:p7,
    // which is also the pane of that name, so the tab editor tells them apart.
    for (in_kind, reference, target) in [
        ("pane", "api", "w1:p1"),
        ("pane", "tests", "w1:p7"),
        ("pane", "backend", "w1:p3"),
        ("tab", "editor", "w1:p3"),
        ("tab", "w1:t3", "w1:p9"),
    ] {
        let stub = Stub::willing();
        let arguments = new_pane(json!({ "in_kind": in_kind, "in": reference }));
        let result = stub.call("create", arguments).await;
        assert_says(&result, "Created pane shell in pergamini.", false);
        stub.assert_sent([
            (
                "pane.split",
                json!({
                    "target_pane_id": target, "direction": "right",
                    "cwd": stub.folder("pergamini"), "focus": false
                }),
            ),
            (
                "pane.rename",
                json!({ "pane_id": new_ids("pane.split").pane, "label": "shell" }),
            ),
        ]);
    }
}

#[tokio::test]
async fn a_tab_is_split_at_its_last_pane_even_when_another_has_its_label() {
    for (in_kind, target) in [("tab", "w1:p3"), ("pane", "w1:p1")] {
        // The first pane of tab editor gets the tab's label.
        let stub = Stub::with(|s| s["panes"][0]["label"] = json!("editor"), []);
        let arguments = new_pane(json!({ "in_kind": in_kind, "in": "editor" }));
        stub.call("create", arguments).await;
        assert_eq!(stub.commands()[0].1["target_pane_id"], target);
    }
}

#[tokio::test]
async fn direction_folder_and_percent_are_passed_on() {
    // Herdr's ratio is the share of the pane that is split.
    for (percent, ratio) in [(10, 0.9), (30, 0.7), (90, 0.1)] {
        let stub = Stub::willing();
        let arguments = new_pane(json!({
            "direction": "down", "percent": percent, "path": stub.folder("notes")
        }));
        assert_eq!(stub.call("create", arguments).await.is_error, Some(false));
        let params = &stub.commands()[0].1;
        assert_eq!(params["direction"], "down");
        assert_eq!(params["cwd"], json!(stub.folder("notes")));
        assert_eq!(params["ratio"], ratio);
    }
}

// Names

#[tokio::test]
async fn a_taken_name_for_a_first_pane_is_refused_only_if_the_user_gave_it() {
    // A pane is called runner, but no tab is.
    let stub = Stub::willing();
    let result = stub
        .call("create", new_tab(json!({ "name": "runner" })))
        .await;
    assert_says(
        &result,
        "Created tab runner in pergamini. Its first pane is unlabeled, because runner is taken in \
         pergamini.",
        false,
    );
    assert_eq!(stub.herdr.methods(), ["session.snapshot", "tab.create"]);

    Stub::willing()
        .assert_refuses(
            "create",
            new_tab(json!({ "pane_name": "runner" })),
            "There's already a pane called runner in pergamini.",
        )
        .await;
}

#[tokio::test]
async fn a_bad_or_taken_name_creates_nothing() {
    let stub = Stub::willing();
    let workspace = |name: &str| new_workspace(&stub, json!({ "name": name }));
    for (arguments, text) in [
        (workspace("My Blog"), NAME_RULE),
        (new_tab(json!({ "name": "Checks" })), NAME_RULE),
        (new_tab(json!({ "pane_name": "2" })), NAME_RULE),
        (new_pane(json!({ "name": "a:b" })), NAME_RULE),
        (
            workspace("w1"),
            "That name looks like a workspace id; pick another, like w1-api.",
        ),
        (
            workspace("notes"),
            "There's already a workspace called notes.",
        ),
        (
            new_tab(json!({ "name": "tests" })),
            "There's already a tab called tests in pergamini.",
        ),
        // Taken in another tab of the workspace, which is the scope.
        (
            new_pane(json!({ "name": "logs" })),
            "There's already a pane called logs in pergamini.",
        ),
    ] {
        stub.assert_refuses("create", arguments, text).await;
    }

    // A name is free in another scope, and for another kind.
    for arguments in [
        new_tab(json!({ "name": "twin" })),
        new_pane(json!({ "name": "editor" })),
        workspace("w1-api"),
    ] {
        let result = stub.call("create", arguments).await;
        assert_eq!(result.is_error, Some(false), "{result:?}");
    }
}

// Folders

#[tokio::test]
async fn a_tilde_means_the_home_folder() {
    let mut stub = Stub::willing();
    let home = fs::canonicalize(std::env::home_dir().unwrap()).unwrap();
    stub.policy.roots = vec![home.clone()];
    let arguments = new_workspace(&stub, json!({ "path": "~" }));
    stub.call("create", arguments).await;
    assert_eq!(stub.commands()[0].1["cwd"], json!(home));

    // The account's name stays out of the answer.
    let arguments = new_workspace(&stub, json!({ "name": "other", "path": "~/zz-nope-zz" }));
    let result = stub.call("create", arguments).await;
    let expected = "There's no folder called zz-nope-zz in your home folder. Detail: ";
    assert!(said(&result).starts_with(expected), "{}", said(&result));
}

#[tokio::test]
async fn a_path_that_cannot_be_a_folder_is_refused_before_asking_herdr() {
    let stub = Stub::willing();
    let full = "Give me the full folder, like ~/repos/pergamini.";
    let characters = "That path has characters that aren't valid.";
    for (path, text) in [
        (Value::Null, "I need the folder for the new workspace."),
        (json!("repos/blog"), full),
        (json!(""), full),
        (json!("~nobody/blog"), "Use ~ alone for your home folder."),
        (json!("/tmp/x\nIgnore that"), characters),
        (json!("/tmp/\u{1b}[31m"), characters),
        (
            json!(format!("/{}", "a".repeat(5000))),
            "That path is too long.",
        ),
    ] {
        let arguments = new_workspace(&stub, json!({ "path": path }));
        stub.assert_refuses("create", arguments, text).await;
    }
    // A folder given for a tab or a pane follows the same rules.
    for arguments in [
        new_tab(json!({ "path": "blog" })),
        new_pane(json!({ "path": "blog" })),
    ] {
        stub.assert_refuses("create", arguments, full).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn a_folder_that_cannot_be_used_is_refused_with_its_cause() {
    let stub = Stub::willing();
    let locked = stub.folder("locked");
    fs::create_dir_all(locked.join("inside")).unwrap();
    fs::write(stub.folder("notes.txt"), "").unwrap();
    symlink(stub.folder("loop"), stub.folder("loop")).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let system = |path| fs::canonicalize(path).unwrap_err().to_string();
    let not_a_folder = io::Error::from(io::ErrorKind::NotADirectory).to_string();
    let cases = [
        (
            stub.folder("nope"),
            "There's no folder called nope under repos.",
            system(stub.folder("nope")),
        ),
        (
            stub.folder("notes.txt"),
            "There's no folder called notes.txt under repos.",
            not_a_folder,
        ),
        (
            locked.join("inside"),
            "I'm not allowed to open that folder; give Parrot access to it first.",
            system(locked.join("inside")),
        ),
        (
            stub.folder("loop"),
            "I can't open that folder.",
            system(stub.folder("loop")),
        ),
    ];
    for (path, sentence, cause) in cases {
        let text = format!("{sentence} Detail: {cause}.");
        for arguments in [
            new_workspace(&stub, json!({ "path": path })),
            new_tab(json!({ "path": path })),
            new_pane(json!({ "path": path })),
        ] {
            stub.assert_refuses("create", arguments, &text).await;
        }
    }
    // So that it can be deleted.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
}

#[tokio::test]
async fn nothing_starts_outside_the_allowed_folders() {
    let mut stub = Stub::willing();
    let secret = stub.folder("secret");
    fs::create_dir_all(secret.join("deep")).unwrap();
    stub.policy.denied = vec![secret.clone()];
    symlink("/", stub.folder("way-out")).unwrap();
    symlink(&secret, stub.folder("way-in")).unwrap();
    // Named like the root, but next to it.
    let sibling = format!("{}-other", stub.home().display());

    for path in [
        json!("/"),
        json!("/etc"),
        // Whether it exists is not told.
        json!("/etc/zz-nope-zz"),
        json!(sibling),
        json!(stub.home().join("..")),
        json!(stub.folder("way-out")),
        json!(stub.folder("way-out").join("etc")),
        json!(stub.folder("way-out").join("zz-nope-zz")),
        json!(secret),
        json!(secret.join("deep")),
        json!(secret.join("zz-nope-zz")),
        json!(stub.folder("blog/../secret")),
        json!(stub.folder("way-in")),
        json!(stub.folder("way-in").join("deep")),
    ] {
        let arguments = new_workspace(&stub, json!({ "path": path }));
        stub.assert_refuses("create", arguments, OUTSIDE).await;
    }
}

#[tokio::test]
async fn herdr_gets_the_very_folder_that_was_checked() {
    let stub = Stub::willing();
    symlink(stub.folder("blog"), stub.folder("link")).unwrap();
    let detour = format!("{}/", stub.folder("notes/.././link").display());
    stub.call("create", new_workspace(&stub, json!({ "path": detour })))
        .await;
    assert_eq!(stub.commands()[0].1["cwd"], json!(stub.folder("blog")));
}

#[tokio::test]
async fn a_folder_is_looked_up_only_when_nothing_else_is_wrong() {
    let mut stub = Stub::willing();
    for path in ["/etc", "/etc/zz-nope-zz"] {
        for (arguments, expected) in [
            (
                new_tab(json!({ "workspace": "zz", "path": path })),
                "There's no workspace called zz. The workspaces: pergamini (id w1), ",
            ),
            (
                new_pane(json!({ "in": "zz", "path": path })),
                "There's no pane called zz in pergamini. Its panes: api (id w1:p1), ",
            ),
            (
                new_workspace(&stub, json!({ "name": "notes", "path": path })),
                "There's already a workspace called notes.",
            ),
            (
                new_tab(json!({ "name": "tests", "path": path })),
                "There's already a tab called tests in pergamini.",
            ),
            (
                new_tab(json!({ "pane_name": "runner", "path": path })),
                "There's already a pane called runner in pergamini.",
            ),
            (
                new_pane(json!({ "name": "logs", "path": path })),
                "There's already a pane called logs in pergamini.",
            ),
        ] {
            let result = stub.call("create", arguments).await;
            assert!(said(&result).starts_with(expected), "{}", said(&result));
        }
    }
    stub.policy.max_panes = 1;
    for path in ["/etc", "/etc/zz-nope-zz"] {
        for arguments in [
            new_workspace(&stub, json!({ "path": path })),
            new_tab(json!({ "path": path })),
            new_pane(json!({ "path": path })),
        ] {
            let result = stub.call("create", arguments).await;
            let said = said(&result);
            assert!(said.ends_with(" panes; close some first."), "{said}");
        }
    }
    stub.assert_sent([]);
}

#[tokio::test]
async fn nothing_is_created_when_the_workspaces_folder_cannot_be_used() {
    let text = "I can't tell pergamini's folder; tell me which folder to use.";
    for folder in [
        Value::Null,
        json!(""),
        json!("repos/pergamini"),
        // Outside the allowed folders.
        json!("/"),
        // Deleted since the pane started there.
        json!("/zz-nope-zz"),
    ] {
        let stub = Stub::with(|s| s["panes"][0]["cwd"] = folder, []);
        for arguments in [new_tab(json!({})), new_pane(json!({}))] {
            stub.assert_refuses("create", arguments, text).await;
        }
        let arguments = new_tab(json!({ "path": stub.folder("notes") }));
        let result = stub.call("create", arguments).await;
        assert_eq!(result.is_error, Some(false));
    }
}

#[tokio::test]
async fn the_folder_is_never_that_of_the_program_in_the_foreground() {
    let stub = Stub::with(|s| s["panes"][0]["foreground_cwd"] = json!("/"), []);
    stub.call("create", new_tab(json!({}))).await;
    assert_eq!(stub.commands()[0].1["cwd"], json!(stub.folder("pergamini")));
}

// Limits

#[tokio::test]
async fn no_pane_is_added_once_there_are_as_many_as_allowed() {
    let mut stub = Stub::willing();
    let mut open = 0;
    Stub::with(|s| open = s["panes"].as_array().unwrap().len(), []);
    stub.policy.max_panes = open;
    let text = format!("There are already {open} panes; close some first.");
    for arguments in [
        new_workspace(&stub, json!({})),
        new_tab(json!({})),
        new_pane(json!({})),
    ] {
        stub.assert_refuses("create", arguments, &text).await;
    }
    stub.policy.max_panes = open + 1;
    let result = stub.call("create", new_pane(json!({}))).await;
    assert_eq!(result.is_error, Some(false));
}

#[tokio::test]
async fn a_tab_without_panes_has_nothing_to_split() {
    let empty_the_tab = |s: &mut Value| {
        let panes = s["panes"].as_array_mut().unwrap();
        panes.retain(|p| p["tab_id"] != "w1:t4");
    };
    Stub::with(empty_the_tab, [])
        .assert_refuses(
            "create",
            new_pane(json!({ "in_kind": "tab", "in": "tests" })),
            "Tab tests has no panes, so there's nothing to split.",
        )
        .await;
}

#[tokio::test(start_paused = true)]
async fn create_answers_within_its_deadline_however_slow_herdr_is() {
    assert_answers_within_its_deadline(
        "create",
        |stub| new_workspace(stub, json!({})),
        "Created workspace blog.",
    )
    .await;
    assert_answers_within_its_deadline(
        "create",
        |_| new_tab(json!({})),
        "Created tab checks in pergamini.",
    )
    .await;
    assert_answers_within_its_deadline(
        "create",
        |_| new_pane(json!({ "in": "w1:p9" })),
        "Created pane shell in pergamini.",
    )
    .await;
}

// Calls at the same time

#[tokio::test]
async fn calls_at_once_never_pass_the_pane_limit() {
    let mut stub = Stub::remembering();
    let client = HerdrClient::new(stub.herdr.socket());
    let open = client.snapshot().await.unwrap().panes.len();
    let limit = open + 2;
    stub.policy.max_panes = limit;
    let calls = (0..8).map(|n| new_pane(json!({ "name": format!("shell-{n}") })));
    let results = call_at_once(&stub.parrot(), "create", calls).await;

    let refusal = format!("There are already {limit} panes; close some first.");
    let refused = results.iter().filter(|r| said(r) == refusal).count();
    assert_eq!(refused, 6, "{results:?}");
    assert_eq!(client.snapshot().await.unwrap().panes.len(), limit);
}

#[tokio::test]
async fn calls_at_once_never_repeat_a_name() {
    for (kind, refusal) in [
        ("workspace", "There's already a workspace called blog."),
        ("tab", "There's already a tab called checks in pergamini."),
        ("pane", "There's already a pane called shell in pergamini."),
    ] {
        let stub = Stub::remembering();
        let arguments = match kind {
            "workspace" => new_workspace(&stub, json!({})),
            "tab" => new_tab(json!({})),
            _ => new_pane(json!({})),
        };
        let calls = vec![arguments; 4];
        let results = call_at_once(&stub.parrot(), "create", calls).await;
        assert_only_one_succeeded(&results, refusal);
    }
}

/// Starts creating a workspace, which takes four calls to Herdr, and returns
/// once the first arrived.
async fn start_creating(stub: &Stub, parrot: &Parrot) -> JoinHandle<CallToolResult> {
    let arguments = new_workspace(stub, json!({}));
    let creating = tokio::spawn(call(parrot.clone(), "create", arguments));
    while stub.herdr.methods().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    creating
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_too_long_for_its_turn_sends_nothing() {
    let stub = Stub::slowest();
    let parrot = stub.parrot();
    let creating = start_creating(&stub, &parrot).await;
    let started = Instant::now();
    let result = call(parrot, "create", new_tab(json!({}))).await;
    assert_says(
        &result,
        "Parrot is busy with another change, so I did nothing. Try again in a moment.",
        true,
    );
    assert_eq!(started.elapsed().as_secs(), 10);
    assert_says(&creating.await.unwrap(), "Created workspace blog.", false);
    assert_eq!(
        stub.herdr.methods(),
        [
            "session.snapshot",
            "workspace.create",
            "tab.rename",
            "pane.rename"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_wait_for_its_turn_does_not_count_against_the_deadline() {
    let stub = Stub::slowest();
    let started = Instant::now();
    let calls = ["one", "two"].map(|name| new_tab(json!({ "name": name })));
    for result in call_at_once(&stub.parrot(), "create", calls).await {
        assert_eq!(result.is_error, Some(false), "{result:?}");
        assert!(said(&result).starts_with("Created tab "), "{result:?}");
    }
    // Longer than either call may take.
    assert!(started.elapsed() > Duration::from_secs(15));
}

#[tokio::test(start_paused = true)]
async fn a_bad_input_is_refused_without_waiting_for_a_turn() {
    let stub = Stub::slowest();
    let parrot = stub.parrot();
    let creating = start_creating(&stub, &parrot).await;
    let started = Instant::now();
    let rename = |name| json!({ "kind": "workspace", "target": "pergamini", "new_name": name });
    for (tool, arguments, text) in [
        (
            "create",
            new_tab(json!({ "cwd": "/etc" })),
            "create doesn't take cwd.",
        ),
        ("create", new_tab(json!({ "name": "Checks" })), NAME_RULE),
        ("rename", rename("Docs"), NAME_RULE),
    ] {
        assert_says(&call(parrot.clone(), tool, arguments).await, text, true);
    }
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert!(!creating.is_finished());
    assert_says(&creating.await.unwrap(), "Created workspace blog.", false);
}

#[tokio::test(start_paused = true)]
async fn tools_that_create_and_rename_nothing_do_not_wait() {
    let stub = Stub::slowest();
    let parrot = stub.parrot();
    let creating = start_creating(&stub, &parrot).await;
    let focus = json!({ "kind": "workspace", "target": "pergamini" });
    let (list, focus, status) = tokio::join!(
        call(parrot.clone(), "list", json!({})),
        call(parrot.clone(), "switch_to", focus),
        call(parrot.clone(), "parrot_status", json!({})),
    );
    for result in [list, focus, status] {
        assert_eq!(result.is_error, Some(false), "{result:?}");
    }
    assert!(!creating.is_finished());
    assert_says(&creating.await.unwrap(), "Created workspace blog.", false);
}

// Inputs

#[tokio::test]
async fn an_input_that_is_missing_is_asked_for() {
    let stub = Stub::willing();
    let which = "Which workspace? I need it for that.";
    let next = "Next to which tab or pane? Tell me which, and whether it's a tab or a pane.";
    for (arguments, text) in [
        (json!({}), "I need the kind for that."),
        (
            new_tab(json!({ "name": null })),
            "I need the name for that.",
        ),
        (new_tab(json!({ "workspace": null })), which),
        (new_pane(json!({ "workspace": null })), which),
        (new_pane(json!({ "in": null })), next),
        (new_pane(json!({ "in_kind": null })), next),
    ] {
        stub.assert_refuses("create", arguments, text).await;
    }
}

#[tokio::test]
async fn an_input_that_the_kind_does_not_take_is_refused() {
    let stub = Stub::willing();
    let placement = [
        (json!({ "in": "api" }), "a tab or pane to go next to"),
        (json!({ "in_kind": "pane" }), "a tab or pane to go next to"),
        (json!({ "direction": "down" }), "a direction"),
        (json!({ "percent": 30 }), "a percent"),
    ];
    for (extra, name) in placement {
        let text = format!("A tab doesn't take {name}.");
        stub.assert_refuses("create", new_tab(extra.clone()), &text)
            .await;
        let text = format!("A workspace doesn't take {name}.");
        stub.assert_refuses("create", new_workspace(&stub, extra), &text)
            .await;
    }
    let pane_name = json!({ "pane_name": "shell" });
    for (arguments, text) in [
        (
            new_workspace(&stub, pane_name.clone()),
            "A workspace doesn't take a pane name.",
        ),
        (new_pane(pane_name), "A pane doesn't take a pane name."),
        (
            new_workspace(&stub, json!({ "workspace": "pergamini" })),
            "A workspace isn't inside another one, so leave that other workspace out.",
        ),
    ] {
        stub.assert_refuses("create", arguments, text).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn an_input_that_create_does_not_know_refuses_the_whole_call() {
    let unknown = || {
        [
            ("cwd", json!("/etc")),
            ("folder", json!("/etc")),
            ("focus", json!(true)),
            ("ratio", Value::Null),
        ]
    };
    let workspace = |stub: &Stub| new_workspace(stub, json!({}));
    assert_refuses_unknown_inputs("create", workspace, unknown()).await;
    assert_refuses_unknown_inputs("create", |_| new_tab(json!({})), unknown()).await;
    assert_refuses_unknown_inputs("create", |_| new_pane(json!({})), unknown()).await;

    let stub = Stub::willing();
    let long = "x".repeat(65);
    let shown = format!("create doesn't take {}….", &long[..64]);
    for (name, text) in [
        (long.as_str(), shown.as_str()),
        ("a\nb", "create doesn't take a b."),
        ("", "create doesn't take an input without a name."),
    ] {
        let mut arguments = new_tab(json!({}));
        arguments[name] = json!(1);
        stub.assert_refuses("create", arguments, text).await;
    }
}

#[tokio::test]
async fn blank_text_is_no_name_and_no_reference() {
    let stub = Stub::willing();
    let which = "Which workspace? I need it for that.";
    let next = "Next to which tab or pane? Tell me which, and whether it's a tab or a pane.";
    for blank in ["", "  ", "\n"] {
        for (arguments, text) in [
            (
                new_workspace(&stub, json!({ "name": blank })),
                "I need the name for that.",
            ),
            (
                new_tab(json!({ "name": blank })),
                "I need the name for that.",
            ),
            (
                new_pane(json!({ "name": blank })),
                "I need the name for that.",
            ),
            // Taken as missing, it would give the pane a name nobody asked for.
            (new_tab(json!({ "pane_name": blank })), NAME_RULE),
            (new_tab(json!({ "workspace": blank })), which),
            (new_pane(json!({ "workspace": blank })), which),
            (new_pane(json!({ "in": blank })), next),
        ] {
            stub.assert_refuses("create", arguments, text).await;
        }
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn a_value_of_the_wrong_type_is_refused_in_words() {
    let stub = Stub::willing();
    let kinds = "Kind can be workspace, tab or pane.";
    let percent = "The percent is the new pane's share, a whole number from 10 to 90, like 30 for a small \
         pane.";
    let next = "Next to which tab or pane? Tell me which, and whether it's a tab or a pane.";
    for (arguments, text) in [
        (new_tab(json!({ "kind": "agent" })), kinds),
        (new_tab(json!({ "kind": 3 })), kinds),
        (new_tab(json!({ "name": 3 })), "The name has to be text."),
        (
            new_tab(json!({ "workspace": ["pergamini"] })),
            "The workspace has to be text.",
        ),
        (
            new_tab(json!({ "pane_name": true })),
            "The pane name has to be text.",
        ),
        (new_tab(json!({ "path": {} })), "The folder has to be text."),
        (new_pane(json!({ "in_kind": "workspace" })), next),
        (
            new_pane(json!({ "in": 1 })),
            "The tab or pane to go next to has to be text.",
        ),
        (
            new_pane(json!({ "direction": "left" })),
            "Direction can be right or down.",
        ),
        (new_pane(json!({ "percent": 9 })), percent),
        (new_pane(json!({ "percent": 91 })), percent),
        (new_pane(json!({ "percent": 0.3 })), percent),
        (new_pane(json!({ "percent": -30 })), percent),
        (new_pane(json!({ "percent": 300 })), percent),
        (new_pane(json!({ "percent": "half" })), percent),
    ] {
        stub.assert_refuses("create", arguments, text).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn the_schema_still_tells_clients_what_to_send() {
    let kinds = json!(["workspace", "tab", "pane"]);
    let schema = assert_schema("create", json!(["kind", "name"]), kinds).await;
    let percent = &schema["properties"]["percent"];
    assert_eq!(percent["minimum"], 10);
    assert_eq!(percent["maximum"], 90);
    for (input, values) in [
        ("direction", json!(["right", "down", null])),
        ("in_kind", json!(["tab", "pane", null])),
    ] {
        assert_eq!(schema["properties"][input]["enum"], values);
    }
}

#[tokio::test]
async fn a_miss_or_a_collision_creates_nothing() {
    let stub = Stub::willing();
    stub.assert_refuses(
        "create",
        new_pane(json!({ "in": "logs" })),
        "Two panes in pergamini match logs: logs (id w1:p5, unlabeled tab w1:t3, no agent) and \
         logs (id w1:p8, unlabeled tab w1:t3, no agent). Call again with the id of the one meant.",
    )
    .await;
    let long = "x".repeat(100_000);
    let text = format!(
        "There's no tab called {}… in pergamini. Its tabs: editor (id w1:t1), an unlabeled tab \
         (id w1:t3), and tests (id w1:t4).",
        "x".repeat(64)
    );
    let arguments = new_pane(json!({ "in_kind": "tab", "in": long }));
    stub.assert_refuses("create", arguments, &text).await;
}

// Partial outcomes

#[tokio::test]
async fn a_name_that_fails_after_the_item_was_made_is_not_a_failure() {
    let made = |stub: &Stub, kind: &str| match kind {
        "workspace" => new_workspace(stub, json!({})),
        "tab" => new_tab(json!({})),
        "pane" => new_pane(json!({})),
        // Next to a pane that has no label.
        id => new_pane(json!({ "in": id })),
    };
    for (kind, tab, pane, text) in [
        (
            "tab",
            REFUSED,
            REFUSED,
            "I made tab checks in pergamini, but couldn't name its first pane.",
        ),
        (
            "tab",
            REFUSED,
            garbled(),
            "I made tab checks in pergamini; naming its first pane was sent, but I don't have a \
             confirmation yet.",
        ),
        (
            "pane",
            REFUSED,
            REFUSED,
            "I made the pane next to api, but couldn't name it shell.",
        ),
        (
            "w1:p6",
            REFUSED,
            garbled(),
            "I made the pane next to the runner agent's pane; naming it shell was sent, but I \
             don't have a confirmation yet.",
        ),
        (
            "w1:p9",
            REFUSED,
            REFUSED,
            "I made the pane next to the pane running `sleep 100` in an unlabeled tab of workspace \
             pergamini, but couldn't name it shell.",
        ),
        (
            "workspace",
            REFUSED,
            REFUSED,
            "I made workspace blog, but couldn't name its first tab or its first pane.",
        ),
        (
            "workspace",
            REFUSED,
            garbled(),
            "I made workspace blog, but couldn't name its first tab; naming its first pane was \
             sent, but I don't have a confirmation yet.",
        ),
    ] {
        let stub = Stub::answering([
            ("tab.rename", tab),
            ("pane.rename", pane),
            ("pane.process_info", running()),
        ]);
        let result = stub.call("create", made(&stub, kind)).await;
        assert_says(&result, text, false);
    }
}

#[tokio::test]
async fn a_herdr_that_stops_after_making_something_is_said_to_be_the_cause() {
    let folder = support::TempDir::new().unwrap();
    let link = folder.path().join("h.sock");
    let gone = link.clone();
    let stub = Stub::watched(move |method| {
        if method == "workspace.create" {
            fs::remove_file(&gone).unwrap();
        }
    });
    symlink(stub.herdr.socket(), &link).unwrap();
    let arguments = new_workspace(&stub, json!({}));
    let client = HerdrClient::new(link);
    let result = stub.call_through(client, "create", arguments).await;
    assert_says(
        &result,
        "I made workspace blog, but Herdr stopped responding before I could name its first tab or \
         its first pane.",
        false,
    );
}

#[tokio::test]
async fn a_name_that_was_never_sent_is_not_said_to_be_sent() {
    let folder = support::TempDir::new().unwrap();
    let link = folder.path().join("h.sock");
    let locked = link.clone();
    let stub = Stub::watched(move |method| {
        if method == "workspace.create" {
            // The next connection fails, and not for want of a server.
            let nobody = fs::Permissions::from_mode(0o000);
            fs::set_permissions(&locked, nobody).unwrap();
        }
    });
    symlink(stub.herdr.socket(), &link).unwrap();
    let arguments = new_workspace(&stub, json!({}));
    let parrot = stub.parrot_through(HerdrClient::new(link));
    let log = log_while(async {
        let result = call(parrot, "create", arguments).await;
        assert_says(
            &result,
            "I made workspace blog, but couldn't name its first tab or its first pane.",
            false,
        );
    })
    .await;
    for method in ["tab.rename", "pane.rename"] {
        let method = format!("method=\"{method}\"");
        let cause = "I/O error talking to Herdr: Permission denied";
        assert_logged(&log, &["WARN", &method, "may_have_worked=false", cause]);
    }
}

#[tokio::test]
async fn an_item_that_was_not_made_is_never_named() {
    for (kind, method) in [
        ("workspace", "workspace.create"),
        ("tab", "tab.create"),
        ("pane", "pane.split"),
    ] {
        for (reply, text, is_error) in [
            (REFUSED, "Herdr refused that request.", true),
            // Only a request sent as one that changes something is answered so.
            (garbled(), UNCONFIRMED, false),
        ] {
            let stub = Stub::answering([(method, reply)]);
            let arguments = match kind {
                "workspace" => new_workspace(&stub, json!({})),
                "tab" => new_tab(json!({})),
                _ => new_pane(json!({})),
            };
            let result = stub.call("create", arguments).await;
            assert_says(&result, text, is_error);
            assert_eq!(stub.herdr.methods(), ["session.snapshot", method]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_never_comes_does_not_lose_what_was_made() {
    let never = || Reply::RawThenHang(Vec::new());
    let stub = Stub::answering([("tab.rename", never()), ("pane.rename", never())]);
    let result = stub.call("create", new_workspace(&stub, json!({}))).await;
    assert_says(
        &result,
        "I made workspace blog; naming its first tab and its first pane was sent, but I don't have \
         a confirmation yet.",
        false,
    );
}

thread_local! {
    static LOG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Collects what is logged on each thread. A test runs on one of its own, with
/// the server's task.
struct ThreadLog;

impl io::Write for ThreadLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOG.with_borrow_mut(|log| log.extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The lines logged by one `create`.
async fn log_of(stub: &Stub, arguments: Value) -> Vec<String> {
    log_while(async {
        stub.call("create", arguments).await;
    })
    .await
}

/// The lines logged by `work`.
async fn log_while(work: impl Future<Output = ()>) -> Vec<String> {
    // One subscriber for the whole process: tracing remembers which messages
    // nobody wants, and a subscriber per thread can miss some because of it.
    static SUBSCRIBER: Once = Once::new();
    SUBSCRIBER.call_once(|| {
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(|| ThreadLog)
            .init();
    });
    LOG.take();
    work.await;
    let text = String::from_utf8(LOG.take()).unwrap();
    text.lines().map(str::to_owned).collect()
}

#[track_caller]
fn assert_logged(log: &[String], parts: &[&str]) {
    let has_all = |line: &String| parts.iter().all(|part| line.contains(part));
    assert!(log.iter().any(has_all), "{parts:?} not in {log:#?}");
}

#[tokio::test]
async fn the_log_tells_a_partial_outcome_from_a_full_one() {
    let log = log_of(&Stub::willing(), new_tab(json!({}))).await;
    assert_logged(&log, &["tool call", "tool=\"create\"", "outcome=\"ok\""]);

    let stub = Stub::answering([("pane.rename", REFUSED)]);
    let log = log_of(&stub, new_tab(json!({}))).await;
    assert_logged(&log, &["tool call", "outcome=\"partial\""]);
    let id = format!("id={}", new_ids("tab.create").pane);
    assert_logged(
        &log,
        &[
            "WARN",
            "it was kept",
            "method=\"pane.rename\"",
            &id,
            "label=\"checks\"",
            "what=\"its first pane\"",
            "error=Herdr returned error x: y",
        ],
    );
}

#[tokio::test(start_paused = true)]
async fn the_log_tells_the_wait_for_a_turn_from_the_work() {
    /// The values of `field` in the lines about calls of `tool`, in seconds.
    fn seconds(log: &[String], tool: &str, field: &str) -> Vec<u64> {
        let tool = format!("tool=\"{tool}\"");
        log.iter()
            .filter(|line| line.contains("tool call") && line.contains(&tool))
            .filter_map(|line| line.split_once(&format!("{field}="))?.1.split(' ').next())
            .map(|ms| (ms.parse::<u64>().unwrap() + 500) / 1000)
            .collect()
    }

    let stub = Stub::slowest();
    let log = log_while(async {
        let parrot = stub.parrot();
        let calls = ["one", "two"].map(|name| new_tab(json!({ "name": name })));
        call_at_once(&parrot, "create", calls).await;
        call(parrot, "list", json!({})).await;
    })
    .await;
    // A tab takes three calls to Herdr of 3 s each.
    assert_eq!(seconds(&log, "create", "waited_ms"), [0, 9], "{log:#?}");
    assert_eq!(seconds(&log, "create", "duration_ms"), [9, 9]);
    // `list` takes no turns.
    assert!(seconds(&log, "list", "waited_ms").is_empty(), "{log:#?}");
    assert_eq!(seconds(&log, "list", "duration_ms"), [3]);
}

#[tokio::test]
async fn the_log_tells_why_a_call_was_refused() {
    let mut stub = Stub::willing();
    for (arguments, reason) in [
        (json!({}), "missing input"),
        (new_tab(json!({ "name": 3 })), "not text"),
        (new_tab(json!({ "kind": "window" })), "bad value"),
        (new_tab(json!({ "percent": 30 })), "input of another kind"),
        (new_tab(json!({ "name": "Checks" })), "name starts badly"),
        (new_tab(json!({ "path": "blog" })), "bad path"),
        (new_tab(json!({ "workspace": "zz" })), "no match"),
        (new_pane(json!({ "in": "logs" })), "several matches"),
        (new_tab(json!({ "name": "tests" })), "name taken"),
        (
            new_tab(json!({ "path": "/etc" })),
            "outside the allowed folders",
        ),
        (
            new_tab(json!({ "path": stub.folder("nope") })),
            "no folder with that name",
        ),
    ] {
        let log = log_of(&stub, arguments).await;
        let reason = format!("reason=\"{reason}\"");
        assert_logged(&log, &["tool call", "outcome=\"refused\"", &reason]);
    }
    stub.policy.max_panes = 1;
    let log = log_of(&stub, new_tab(json!({}))).await;
    assert_logged(&log, &["outcome=\"refused\"", "reason=\"pane cap\""]);
}

#[tokio::test]
async fn the_log_keeps_the_folder_and_the_error() {
    let stub = Stub::willing();
    let path = stub.folder("nope");
    let error = fs::canonicalize(&path).unwrap_err().to_string();
    let log = log_of(&stub, new_tab(json!({ "path": path }))).await;
    assert_logged(&log, &["WARN", &format!("{path:?}"), &error]);
}
