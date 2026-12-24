//! `create`, `rename` and `switch_to`, driven by a real MCP client against a
//! stub Herdr with the snapshot recorded from Herdr 0.7.5.

mod support;

use std::{collections::BTreeMap, fs, time::Duration};

use herdr_parrot::{Parrot, herdr::HerdrClient};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
};
use serde_json::{Value, json};
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
};

/// The folder of pergamini's first pane in the recorded snapshot.
const PERGAMINI_FOLDER: &str = "/Users/polly/repos/pergamini";
const NAME_RULE: &str = "Names use lowercase letters, digits, hyphens and underscores, start with \
                         a letter, and have at most 32 characters, like pergamini-logs.";
const REFUSED: Reply = Reply::Error {
    code: "x",
    message: "y",
};

fn recorded() -> Value {
    serde_json::from_str(include_str!("fixtures/snapshot.json")).unwrap()
}

/// What Herdr answers when all goes well.
fn answer(method: &str, snapshot: &Value) -> Value {
    match method {
        "session.snapshot" => snapshot.clone(),
        "workspace.create" => json!({
            "type": "workspace_created",
            "workspace": { "workspace_id": "w9" },
            "tab": { "tab_id": "w9:t1" },
            "root_pane": { "pane_id": "w9:p1" }
        }),
        "tab.create" => json!({
            "type": "tab_created",
            "tab": { "tab_id": "w1:t9" },
            "root_pane": { "pane_id": "w1:pA" }
        }),
        "pane.split" => json!({ "type": "pane_info", "pane": { "pane_id": "w1:pA" } }),
        _ => json!({ "type": "ok" }),
    }
}

/// A Herdr that does everything it is asked.
fn willing() -> FakeHerdr {
    herdr_with(recorded(), [])
}

/// A Herdr that answers the given methods in its own way.
fn herdr_with<const N: usize>(snapshot: Value, special: [(&'static str, Reply); N]) -> FakeHerdr {
    let special = BTreeMap::from(special);
    FakeHerdr::start(move |request| {
        let method = request["method"].as_str().unwrap();
        special
            .get(method)
            .cloned()
            .unwrap_or_else(|| Reply::Result(answer(method, &snapshot)))
    })
    .unwrap()
}

async fn call_with(parrot: Parrot, tool: &'static str, arguments: Value) -> CallToolResult {
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server =
        tokio::spawn(async move { anyhow::Ok(parrot.serve(server_io).await?.waiting().await?) });
    let client = ().serve(client_io).await.unwrap();
    let arguments = arguments.as_object().unwrap().clone();
    let result = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap();
    client.cancel().await.unwrap();
    server.await.unwrap().unwrap();
    result
}

async fn call(herdr: &FakeHerdr, tool: &'static str, arguments: Value) -> CallToolResult {
    let client = HerdrClient::new(herdr.socket());
    call_with(Parrot::new(client, Duration::from_secs(5)), tool, arguments).await
}

#[track_caller]
fn assert_says(result: &CallToolResult, text: &str, is_error: bool) {
    assert_eq!(result.content[0].as_text().unwrap().text, text);
    assert_eq!(result.is_error, Some(is_error), "{result:?}");
}

/// The requests that change something, in order.
fn commands(herdr: &FakeHerdr) -> Vec<(String, Value)> {
    herdr
        .requests()
        .into_iter()
        .filter(|r| r["method"] != "session.snapshot")
        .map(|r| {
            (
                r["method"].as_str().unwrap().to_owned(),
                r["params"].clone(),
            )
        })
        .collect()
}

#[track_caller]
fn assert_sent<const N: usize>(herdr: &FakeHerdr, expected: [(&str, Value); N]) {
    assert_eq!(
        commands(herdr),
        expected.map(|(method, params)| (method.to_owned(), params))
    );
}

/// Calls `tool` and requires a refusal in these words, with nothing changed.
async fn assert_refused(tool: &'static str, arguments: Value, text: &str) {
    let herdr = willing();
    let result = call(&herdr, tool, arguments.clone()).await;
    assert_eq!(
        result.content[0].as_text().unwrap().text,
        text,
        "{tool} {arguments}"
    );
    assert_eq!(result.is_error, Some(true));
    assert_sent(&herdr, []);
}

fn with(mut base: Value, changes: Value) -> Value {
    let Value::Object(changes) = changes else {
        panic!("changes must be an object");
    };
    for (key, value) in changes {
        if value.is_null() {
            base.as_object_mut().unwrap().remove(&key);
        } else {
            base[key] = value;
        }
    }
    base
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

// create: workspace

#[tokio::test]
async fn a_new_workspace_gives_its_name_to_its_first_tab_and_pane() {
    let folder = TempDir::new().unwrap();
    let herdr = willing();
    let arguments = json!({ "kind": "workspace", "name": "blog", "path": folder.path() });
    let result = call(&herdr, "create", arguments).await;

    assert_says(&result, "Created workspace blog.", false);
    assert_sent(
        &herdr,
        [
            (
                "workspace.create",
                json!({ "cwd": folder.path(), "label": "blog", "focus": false }),
            ),
            ("tab.rename", json!({ "tab_id": "w9:t1", "label": "blog" })),
            (
                "pane.rename",
                json!({ "pane_id": "w9:p1", "label": "blog" }),
            ),
        ],
    );
}

#[tokio::test]
async fn a_tilde_means_the_home_folder() {
    let herdr = willing();
    let arguments = json!({ "kind": "workspace", "name": "home", "path": "~" });
    call(&herdr, "create", arguments).await;
    let home = std::env::home_dir().unwrap();
    assert_eq!(commands(&herdr)[0].1["cwd"], json!(home));
}

#[tokio::test]
async fn a_new_workspace_needs_an_existing_folder() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("notes.txt");
    fs::write(&file, "").unwrap();
    let parent = folder.path().file_name().unwrap().to_str().unwrap();

    let workspace = |path: Value| json!({ "kind": "workspace", "name": "blog", "path": path });
    let full = "Give me the full folder, like ~/repos/pergamini.";
    for (path, text) in [
        (
            Value::Null,
            "I need the folder for the new workspace.".into(),
        ),
        (json!("repos/blog"), full.to_owned()),
        (json!(""), full.to_owned()),
        (json!("~nobody/blog"), full.to_owned()),
        (
            json!(folder.path().join("blog")),
            format!("There's no folder called blog under {parent}."),
        ),
        (
            json!(file),
            format!("There's no folder called notes.txt under {parent}."),
        ),
    ] {
        assert_refused("create", workspace(path), &text).await;
    }
    // A folder given for a tab or a pane follows the same rules.
    assert_refused("create", new_tab(json!({ "path": "blog" })), full).await;
    assert_refused("create", new_pane(json!({ "path": "blog" })), full).await;
}

// create: tab

#[tokio::test]
async fn a_new_tab_starts_in_its_workspaces_folder_and_names_its_first_pane() {
    for (pane_name, label) in [(Value::Null, "checks"), (json!("watcher"), "watcher")] {
        let herdr = willing();
        let result = call(&herdr, "create", new_tab(json!({ "pane_name": pane_name }))).await;
        assert_says(&result, "Created tab checks in pergamini.", false);
        assert_sent(
            &herdr,
            [
                (
                    "tab.create",
                    json!({
                        "workspace_id": "w1", "cwd": PERGAMINI_FOLDER, "label": "checks",
                        "focus": false
                    }),
                ),
                ("pane.rename", json!({ "pane_id": "w1:pA", "label": label })),
            ],
        );
    }
}

#[tokio::test]
async fn a_taken_name_for_a_first_pane_is_refused_only_if_the_user_gave_it() {
    // A pane is called runner, but no tab is.
    let herdr = willing();
    let result = call(&herdr, "create", new_tab(json!({ "name": "runner" }))).await;
    assert_says(
        &result,
        "Created tab runner in pergamini. Its first pane is unlabeled, because runner is taken in \
         pergamini.",
        false,
    );
    assert_eq!(herdr.methods(), ["session.snapshot", "tab.create"]);

    assert_refused(
        "create",
        new_tab(json!({ "pane_name": "runner" })),
        "There's already a pane called runner in pergamini.",
    )
    .await;
}

// create: pane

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
        let herdr = willing();
        let arguments = new_pane(json!({ "in_kind": in_kind, "in": reference }));
        let result = call(&herdr, "create", arguments).await;
        assert_says(&result, "Created pane shell in pergamini.", false);
        assert_sent(
            &herdr,
            [
                (
                    "pane.split",
                    json!({
                        "target_pane_id": target, "direction": "right",
                        "cwd": PERGAMINI_FOLDER, "focus": false
                    }),
                ),
                (
                    "pane.rename",
                    json!({ "pane_id": "w1:pA", "label": "shell" }),
                ),
            ],
        );
    }
}

#[tokio::test]
async fn a_tab_is_split_at_its_last_pane_even_when_another_has_its_label() {
    let mut snapshot = recorded();
    let panes = snapshot["snapshot"]["panes"].as_array_mut().unwrap();
    // The first pane of tab editor gets the tab's label.
    panes[0]["label"] = json!("editor");
    let herdr = herdr_with(snapshot, []);
    for (in_kind, target) in [("tab", "w1:p3"), ("pane", "w1:p1")] {
        let arguments = new_pane(json!({ "in_kind": in_kind, "in": "editor" }));
        call(&herdr, "create", arguments).await;
        let split = commands(&herdr)
            .into_iter()
            .rfind(|(method, _)| method == "pane.split");
        assert_eq!(split.unwrap().1["target_pane_id"], target);
    }
}

#[tokio::test]
async fn direction_folder_and_ratio_are_passed_on() {
    let folder = TempDir::new().unwrap();
    let herdr = willing();
    let arguments = new_pane(json!({ "direction": "down", "ratio": 0.3, "path": folder.path() }));
    call(&herdr, "create", arguments).await;
    let params = &commands(&herdr)[0].1;
    assert_eq!(params["direction"], "down");
    assert_eq!(params["cwd"], json!(folder.path()));
    // Herdr's ratio is the share of the pane that is split.
    assert_eq!(params["ratio"], 0.7);

    for ratio in [0.1, 0.9] {
        let result = call(&herdr, "create", new_pane(json!({ "ratio": ratio }))).await;
        assert_eq!(result.is_error, Some(false), "{ratio}");
    }
    for ratio in [
        json!(0.09),
        json!(0.91),
        json!(0),
        json!(1),
        json!(-0.3),
        json!(30),
    ] {
        assert_refused(
            "create",
            new_pane(json!({ "ratio": ratio })),
            "The ratio is the new pane's share, from 0.1 to 0.9, like 0.3 for a small pane.",
        )
        .await;
    }
}

#[tokio::test]
async fn nothing_is_created_when_the_workspaces_folder_is_unknown() {
    for unknown in [Value::Null, json!("")] {
        let mut snapshot = recorded();
        snapshot["snapshot"]["panes"][0]["cwd"] = unknown;
        let herdr = herdr_with(snapshot, []);
        for arguments in [new_tab(json!({})), new_pane(json!({}))] {
            assert_says(
                &call(&herdr, "create", arguments).await,
                "I can't tell pergamini's folder; tell me which folder to use.",
                true,
            );
        }
        assert_sent(&herdr, []);

        let folder = TempDir::new().unwrap();
        let result = call(&herdr, "create", new_tab(json!({ "path": folder.path() }))).await;
        assert_eq!(result.is_error, Some(false));
    }
}

// create: what is refused

#[tokio::test]
async fn a_bad_or_taken_name_creates_nothing() {
    let folder = TempDir::new().unwrap();
    let workspace =
        |name: &str| json!({ "kind": "workspace", "name": name, "path": folder.path() });
    for arguments in [
        workspace("My Blog"),
        new_tab(json!({ "name": "Checks" })),
        new_tab(json!({ "pane_name": "2" })),
        new_pane(json!({ "name": "a:b" })),
    ] {
        assert_refused("create", arguments, NAME_RULE).await;
    }
    assert_refused(
        "create",
        workspace("w1"),
        "That name looks like a workspace id; pick another, like w1-api.",
    )
    .await;
    assert_refused(
        "create",
        workspace("notes"),
        "There's already a workspace called notes.",
    )
    .await;
    assert_refused(
        "create",
        new_tab(json!({ "name": "tests" })),
        "There's already a tab called tests in pergamini.",
    )
    .await;
    // Taken in another tab of the workspace, which is the scope.
    assert_refused(
        "create",
        new_pane(json!({ "name": "logs" })),
        "There's already a pane called logs in pergamini.",
    )
    .await;

    // A name is free in another scope, and for another kind.
    for arguments in [
        new_tab(json!({ "name": "twin" })),
        new_pane(json!({ "name": "editor" })),
        workspace("w1-api"),
    ] {
        let result = call(&willing(), "create", arguments).await;
        assert_eq!(result.is_error, Some(false), "{result:?}");
    }
}

#[tokio::test]
async fn a_missing_input_is_asked_for_in_words() {
    let which = "Which workspace? I need it for that.";
    let next = "Next to which tab or pane? Tell me which, and whether it's a tab or a pane.";
    for (tool, arguments, text) in [
        ("create", new_tab(json!({ "workspace": null })), which),
        ("create", new_pane(json!({ "workspace": null })), which),
        ("create", new_pane(json!({ "in": null })), next),
        ("create", new_pane(json!({ "in_kind": null })), next),
        (
            "create",
            new_tab(json!({ "name": null })),
            "I need the name for that.",
        ),
        ("create", json!({}), "I need the kind for that."),
        ("rename", json!({}), "I need the kind for that."),
        (
            "rename",
            json!({ "kind": "tab", "new_name": "x" }),
            "I need the target for that.",
        ),
        (
            "rename",
            json!({ "kind": "tab", "target": "tests" }),
            "I need the new name for that.",
        ),
        (
            "rename",
            json!({ "kind": "tab", "target": "tests", "new_name": "x" }),
            which,
        ),
        (
            "switch_to",
            json!({ "kind": "tab" }),
            "I need the target for that.",
        ),
        (
            "switch_to",
            json!({ "kind": "tab", "target": "tests" }),
            which,
        ),
        (
            "switch_to",
            json!({ "kind": "agent", "target": "backend" }),
            which,
        ),
    ] {
        assert_refused(tool, arguments, text).await;
    }
}

#[tokio::test]
async fn the_schema_still_requires_what_every_call_needs() {
    let parrot = Parrot::new(HerdrClient::new("/nonexistent"), Duration::from_secs(5));
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server =
        tokio::spawn(async move { anyhow::Ok(parrot.serve(server_io).await?.waiting().await?) });
    let client = ().serve(client_io).await.unwrap();
    let tools = client.list_all_tools().await.unwrap();
    client.cancel().await.unwrap();
    server.await.unwrap().unwrap();

    for (name, required) in [
        ("create", json!(["kind", "name"])),
        ("rename", json!(["kind", "target", "new_name"])),
        ("switch_to", json!(["kind", "target"])),
    ] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        assert_eq!(tool.input_schema["required"], required, "{name}");
        let kinds = &tool.input_schema["properties"]["kind"]["enum"];
        assert_eq!(kinds[0], "workspace", "{name}: {kinds}");
    }
}

// create: partial outcomes

#[tokio::test]
async fn a_name_that_fails_after_the_item_was_made_is_not_a_failure() {
    let folder = TempDir::new().unwrap();
    let workspace = json!({ "kind": "workspace", "name": "blog", "path": folder.path() });
    let garbled = || Reply::Raw(b"hello\n".to_vec());
    for (arguments, tab, pane, text) in [
        (
            new_tab(json!({ "name": "checks" })),
            REFUSED,
            REFUSED,
            "I made tab checks in pergamini, but couldn't name its first pane.",
        ),
        (
            new_tab(json!({ "name": "checks" })),
            REFUSED,
            garbled(),
            "I made tab checks in pergamini; naming its first pane was sent, but I don't have a \
             confirmation yet.",
        ),
        (
            new_pane(json!({})),
            REFUSED,
            REFUSED,
            "I made the pane next to api, but couldn't name it shell.",
        ),
        (
            new_pane(json!({ "in": "w1:p6" })),
            REFUSED,
            garbled(),
            "I made the pane next to the runner agent's pane; naming it shell was sent, but I \
             don't have a confirmation yet.",
        ),
        (
            workspace.clone(),
            REFUSED,
            REFUSED,
            "I made workspace blog, but couldn't name its first tab or its first pane.",
        ),
        (
            workspace,
            REFUSED,
            garbled(),
            "I made workspace blog, but couldn't name its first tab; naming its first pane was \
             sent, but I don't have a confirmation yet.",
        ),
    ] {
        let herdr = herdr_with(recorded(), [("tab.rename", tab), ("pane.rename", pane)]);
        assert_says(&call(&herdr, "create", arguments).await, text, false);
    }
}

#[tokio::test]
async fn an_item_that_was_not_made_is_never_named() {
    let garbled = Reply::Raw(b"hello\n".to_vec());
    for (reply, text, is_error) in [
        (REFUSED, "Herdr refused that request.", true),
        (
            garbled,
            "I sent it, but I don't have a confirmation yet.",
            false,
        ),
    ] {
        let herdr = herdr_with(recorded(), [("tab.create", reply)]);
        let result = call(&herdr, "create", new_tab(json!({}))).await;
        assert_says(&result, text, is_error);
        assert_eq!(herdr.methods(), ["session.snapshot", "tab.create"]);
    }
}

#[tokio::test]
async fn slow_calls_do_not_lose_the_partial_outcome_to_the_usual_deadline() {
    const USUAL: Duration = Duration::from_millis(50);
    let folder = TempDir::new().unwrap();
    let slow = |method| {
        let wait = Duration::from_millis(100);
        (method, Reply::Slow(wait, answer(method, &recorded())))
    };
    let herdr = herdr_with(
        recorded(),
        [
            slow("session.snapshot"),
            slow("workspace.create"),
            slow("tab.rename"),
            ("pane.rename", Reply::RawThenHang(Vec::new())),
        ],
    );
    let client = HerdrClient::new(herdr.socket()).with_timeout(Duration::from_millis(500));
    let arguments = json!({ "kind": "workspace", "name": "blog", "path": folder.path() });
    let result = call_with(Parrot::new(client, USUAL), "create", arguments).await;
    assert_says(
        &result,
        "I made workspace blog; naming its first pane was sent, but I don't have a confirmation \
         yet.",
        false,
    );
}

// rename

#[tokio::test]
async fn rename_labels_the_resolved_entity() {
    for (arguments, method, params, text) in [
        (
            json!({ "kind": "workspace", "target": "Pergamini Docs", "new_name": "manual" }),
            "workspace.rename",
            json!({ "workspace_id": "w2", "label": "manual" }),
            "Renamed workspace Pergamini Docs to manual.",
        ),
        (
            json!({ "kind": "tab", "target": "tests", "new_name": "checks", "workspace": "w1" }),
            "tab.rename",
            json!({ "tab_id": "w1:t4", "label": "checks" }),
            "Renamed tab tests to checks.",
        ),
        (
            json!({
                "kind": "tab", "target": "w1:t3", "new_name": "logs", "workspace": "pergamini"
            }),
            "tab.rename",
            json!({ "tab_id": "w1:t3", "label": "logs" }),
            "Renamed an unlabeled tab to logs.",
        ),
        (
            json!({
                "kind": "pane", "target": "w1:p6", "new_name": "shell", "workspace": "pergamini"
            }),
            "pane.rename",
            json!({ "pane_id": "w1:p6", "label": "shell" }),
            "Renamed the runner agent's pane to shell.",
        ),
        // Its own name does not count as taken.
        (
            json!({
                "kind": "pane", "target": "api", "new_name": "api", "workspace": "pergamini"
            }),
            "pane.rename",
            json!({ "pane_id": "w1:p1", "label": "api" }),
            "Renamed pane api to api.",
        ),
    ] {
        let herdr = willing();
        assert_says(&call(&herdr, "rename", arguments).await, text, false);
        assert_sent(&herdr, [(method, params)]);
    }
}

#[tokio::test]
async fn a_bad_or_taken_new_name_renames_nothing() {
    let rename = |kind: &str, target: &str, new_name: &str| {
        json!({
            "kind": kind, "target": target, "new_name": new_name, "workspace": "pergamini"
        })
    };
    for (arguments, text) in [
        (rename("workspace", "pergamini", "My Work"), NAME_RULE),
        (rename("tab", "tests", "2"), NAME_RULE),
        (rename("pane", "api", "Api"), NAME_RULE),
        (
            rename("workspace", "pergamini", "w2"),
            "That name looks like a workspace id; pick another, like w1-api.",
        ),
        (
            rename("workspace", "pergamini", "notes"),
            "There's already a workspace called notes.",
        ),
        (
            rename("tab", "tests", "editor"),
            "There's already a tab called editor in pergamini.",
        ),
        (
            rename("pane", "api", "tests"),
            "There's already a pane called tests in pergamini.",
        ),
    ] {
        assert_refused("rename", arguments, text).await;
    }
}

#[tokio::test]
async fn a_new_name_resolves_from_then_on() {
    let mut snapshot = recorded();
    snapshot["snapshot"]["tabs"][2]["label"] = json!("checks");
    let herdr = herdr_with(snapshot, []);
    let arguments = json!({ "kind": "tab", "target": "checks", "workspace": "pergamini" });
    call(&herdr, "switch_to", arguments).await;
    assert_sent(&herdr, [("tab.focus", json!({ "tab_id": "w1:t4" }))]);
}

// switch_to

#[tokio::test]
async fn switch_to_focuses_the_resolved_entity_and_says_what_is_in_front() {
    for (kind, target, method, params, text) in [
        (
            "workspace",
            "pergamini",
            "workspace.focus",
            json!({ "workspace_id": "w1" }),
            "Pergamini is in front.",
        ),
        (
            "tab",
            "tests",
            "tab.focus",
            json!({ "tab_id": "w1:t4" }),
            "Tab tests in pergamini is in front.",
        ),
        (
            "pane",
            "api",
            "pane.focus",
            json!({ "pane_id": "w1:p1" }),
            "Pane api in tab editor is in front.",
        ),
        (
            "pane",
            "w1:p6",
            "pane.focus",
            json!({ "pane_id": "w1:p6" }),
            "The runner agent's pane in tab tests is in front.",
        ),
        (
            "agent",
            "backend",
            "agent.focus",
            json!({ "target": "w1:p3" }),
            "The backend agent in tab editor is in front.",
        ),
        // An agent with no name is reached by the id of its pane.
        (
            "agent",
            "w1:p2",
            "agent.focus",
            json!({ "target": "w1:p2" }),
            "A claude agent with no agreed name in tab editor is in front.",
        ),
    ] {
        let herdr = willing();
        let arguments = json!({ "kind": kind, "target": target, "workspace": "pergamini" });
        assert_says(&call(&herdr, "switch_to", arguments).await, text, false);
        assert_sent(&herdr, [(method, params)]);
    }
}

// All three

#[tokio::test]
async fn a_miss_or_a_collision_changes_nothing() {
    let twins = "Two panes in pergamini match logs: logs (id w1:p5, unlabeled tab w1:t3, no \
                 agent) and logs (id w1:p8, unlabeled tab w1:t3, no agent). Call again with the \
                 id of the one meant.";
    let tabs = "There's no tab called tets in pergamini. Its tabs: editor (id w1:t1), an \
                unlabeled tab (id w1:t3), and tests (id w1:t4).";
    let on = |kind: &str, target: &str| {
        json!({
            "kind": kind, "target": target, "new_name": "x", "workspace": "pergamini"
        })
    };
    for tool in ["rename", "switch_to"] {
        assert_refused(tool, on("pane", "logs"), twins).await;
        assert_refused(tool, on("tab", "tets"), tabs).await;
    }
    assert_refused("create", new_pane(json!({ "in": "logs" })), twins).await;
    let in_tab = new_pane(json!({ "in_kind": "tab", "in": "tets" }));
    assert_refused("create", in_tab, tabs).await;
}

#[tokio::test]
async fn an_unanswered_change_is_reported_as_sent() {
    for (tool, method) in [("rename", "tab.rename"), ("switch_to", "tab.focus")] {
        let herdr = herdr_with(recorded(), [(method, Reply::Raw(b"hello\n".to_vec()))]);
        let arguments = json!({
            "kind": "tab", "target": "tests", "new_name": "checks", "workspace": "pergamini"
        });
        assert_says(
            &call(&herdr, tool, arguments).await,
            "I sent it, but I don't have a confirmation yet.",
            false,
        );
    }
}
