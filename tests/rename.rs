//! `rename`, driven by a real MCP client against a stub Herdr.

mod common;
mod support;

use common::{
    NAME_RULE, Stub, UNCONFIRMED, assert_answers_within_its_deadline, assert_only_one_succeeded,
    assert_refuses_unknown_inputs, assert_says, assert_schema, call_at_once, garbled, running,
    with,
};
use serde_json::{Value, json};

fn rename(kind: &str, target: &str, new_name: &str) -> Value {
    let base = json!({ "kind": kind, "target": target, "new_name": new_name });
    match kind {
        "workspace" => base,
        _ => with(base, json!({ "workspace": "pergamini" })),
    }
}

#[tokio::test]
async fn rename_labels_the_resolved_entity() {
    for (arguments, method, params, text) in [
        (
            rename("workspace", "Pergamini Docs", "manual"),
            "workspace.rename",
            json!({ "workspace_id": "w2", "label": "manual" }),
            "Renamed workspace Pergamini Docs to manual.",
        ),
        (
            rename("workspace", "w7", "scratch"),
            "workspace.rename",
            json!({ "workspace_id": "w7", "label": "scratch" }),
            "Renamed an unlabeled workspace to scratch.",
        ),
        (
            rename("tab", "tests", "checks"),
            "tab.rename",
            json!({ "tab_id": "w1:t4", "label": "checks" }),
            "Renamed tab tests to checks.",
        ),
        (
            rename("tab", "w1:t3", "logs"),
            "tab.rename",
            json!({ "tab_id": "w1:t3", "label": "logs" }),
            "Renamed an unlabeled tab to logs.",
        ),
        (
            rename("pane", "w1:p6", "shell"),
            "pane.rename",
            json!({ "pane_id": "w1:p6", "label": "shell" }),
            "Renamed the runner agent's pane to shell.",
        ),
        // Its own name does not count as taken.
        (
            rename("workspace", "pergamini", "pergamini"),
            "workspace.rename",
            json!({ "workspace_id": "w1", "label": "pergamini" }),
            "Renamed workspace pergamini to pergamini.",
        ),
        (
            rename("tab", "tests", "tests"),
            "tab.rename",
            json!({ "tab_id": "w1:t4", "label": "tests" }),
            "Renamed tab tests to tests.",
        ),
        (
            rename("pane", "api", "api"),
            "pane.rename",
            json!({ "pane_id": "w1:p1", "label": "api" }),
            "Renamed pane api to api.",
        ),
    ] {
        let stub = Stub::willing();
        assert_says(&stub.call("rename", arguments).await, text, false);
        stub.assert_sent([(method, params)]);
    }
}

#[tokio::test]
async fn an_unlabeled_pane_is_called_by_what_is_known_of_it() {
    // It has neither a label nor an agent.
    const PANE: usize = 5;
    let in_folder = |cwd: Value| {
        Stub::with(
            |s| {
                assert_eq!(s["panes"][PANE]["pane_id"], "w1:p9");
                s["panes"][PANE]["cwd"] = cwd;
            },
            [],
        )
    };
    let home = std::env::home_dir().unwrap();
    let long = format!("/srv/{}", "a".repeat(100));
    for (stub, old) in [
        (
            Stub::answering([("pane.process_info", running())]),
            "the pane running `sleep 100` in an unlabeled tab of workspace pergamini".to_owned(),
        ),
        (
            in_folder(json!("/srv/blog")),
            "the pane in /srv/blog, in an unlabeled tab".to_owned(),
        ),
        (
            in_folder(json!(home.join("repos/blog"))),
            "the pane in ~/repos/blog, in an unlabeled tab".to_owned(),
        ),
        (
            in_folder(json!(long)),
            format!("the pane in {}…, in an unlabeled tab", &long[..64]),
        ),
        (
            in_folder(Value::Null),
            "an unlabeled pane in an unlabeled tab".to_owned(),
        ),
    ] {
        let result = stub.call("rename", rename("pane", "w1:p9", "shell")).await;
        assert_says(&result, &format!("Renamed {old} to shell."), false);
    }

    // Not knowing what runs there is no reason to fail.
    let stub = Stub::answering([("pane.process_info", garbled())]);
    let result = stub.call("rename", rename("pane", "w1:p9", "shell")).await;
    assert_eq!(result.is_error, Some(false));
    assert_eq!(stub.commands().len(), 1);
}

#[tokio::test]
async fn a_bad_or_taken_new_name_renames_nothing() {
    let stub = Stub::willing();
    for (arguments, text) in [
        (rename("workspace", "pergamini", "My Work"), NAME_RULE),
        (rename("tab", "tests", "2"), NAME_RULE),
        (rename("pane", "api", "Api"), NAME_RULE),
        (
            rename("workspace", "pergamini", "w2"),
            "That name looks like a workspace id; pick another, like w1-api.",
        ),
    ] {
        stub.assert_refuses("rename", arguments, text).await;
    }
    // None of those needed Herdr.
    assert!(stub.herdr.methods().is_empty());

    for (arguments, text) in [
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
        stub.assert_refuses("rename", arguments, text).await;
    }
}

#[tokio::test]
async fn of_two_calls_at_once_only_one_gets_the_name() {
    let stub = Stub::remembering();
    let calls = ["editor", "tests"].map(|tab| rename("tab", tab, "checks"));
    let results = call_at_once(&stub.parrot(), "rename", calls).await;
    let refusal = "There's already a tab called checks in pergamini.";
    assert_only_one_succeeded(&results, refusal);
    assert_eq!(stub.commands().len(), 1);
}

#[tokio::test]
async fn an_input_that_is_missing_wrong_or_out_of_place_is_refused_in_words() {
    let stub = Stub::willing();
    let tab = |changes| with(rename("tab", "tests", "x"), changes);
    for (arguments, text) in [
        (json!({}), "I need the kind for that."),
        (
            tab(json!({ "target": null })),
            "I need the target for that.",
        ),
        (tab(json!({ "target": "" })), "I need the target for that."),
        (
            tab(json!({ "new_name": " " })),
            "I need the new name for that.",
        ),
        (
            tab(json!({ "workspace": "" })),
            "Which workspace? I need it for that.",
        ),
        (
            tab(json!({ "new_name": null })),
            "I need the new name for that.",
        ),
        (
            tab(json!({ "workspace": null })),
            "Which workspace? I need it for that.",
        ),
        (
            tab(json!({ "kind": "agent" })),
            "Agents are named with name_agent, not rename.",
        ),
        (
            tab(json!({ "kind": "window" })),
            "Kind can be workspace, tab or pane.",
        ),
        (tab(json!({ "target": 2 })), "The target has to be text."),
        (
            tab(json!({ "new_name": 2 })),
            "The new name has to be text.",
        ),
        (
            tab(json!({ "kind": "workspace" })),
            "A workspace isn't inside another one, so leave that other workspace out.",
        ),
    ] {
        stub.assert_refuses("rename", arguments, text).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn an_input_that_rename_does_not_know_refuses_the_whole_call() {
    let valid = |_: &Stub| rename("tab", "tests", "checks");
    let unknown = [("pane_name", json!("x")), ("name", json!("x"))];
    assert_refuses_unknown_inputs("rename", valid, unknown).await;
}

#[tokio::test]
async fn the_schema_still_tells_clients_what_to_send() {
    let required = json!(["kind", "target", "new_name"]);
    assert_schema("rename", required, json!(["workspace", "tab", "pane"])).await;
}

#[tokio::test]
async fn a_miss_or_a_collision_renames_nothing() {
    let stub = Stub::willing();
    for (arguments, text) in [
        (
            rename("pane", "logs", "x"),
            "Two panes in pergamini match logs: logs (id w1:p5, unlabeled tab w1:t3, no agent) \
             and logs (id w1:p8, unlabeled tab w1:t3, no agent). Call again with the id of the \
             one meant.",
        ),
        (
            rename("tab", "tets", "x"),
            "There's no tab called tets in pergamini. Its tabs: editor (id w1:t1), an unlabeled \
             tab (id w1:t3), and tests (id w1:t4).",
        ),
    ] {
        stub.assert_refuses("rename", arguments, text).await;
    }
}

#[tokio::test]
async fn an_unanswered_rename_is_reported_as_sent() {
    for (arguments, method) in [
        (rename("workspace", "w2", "manual"), "workspace.rename"),
        (rename("tab", "tests", "checks"), "tab.rename"),
        (rename("pane", "api", "shell"), "pane.rename"),
    ] {
        let stub = Stub::answering([(method, garbled())]);
        assert_says(&stub.call("rename", arguments).await, UNCONFIRMED, false);
    }
}

#[tokio::test(start_paused = true)]
async fn rename_answers_within_its_deadline_however_slow_herdr_is() {
    // The pane has no label, which takes one more request to describe.
    let stub = Stub::willing();
    let folder = stub.call("rename", rename("pane", "w1:p9", "shell")).await;
    assert_eq!(
        stub.herdr.methods(),
        ["session.snapshot", "pane.process_info", "pane.rename"]
    );
    assert_eq!(folder.is_error, Some(false));

    for (arguments, text) in [
        (
            rename("workspace", "w2", "manual"),
            "Renamed workspace Pergamini Docs to manual.",
        ),
        (
            rename("tab", "tests", "checks"),
            "Renamed tab tests to checks.",
        ),
        (rename("pane", "api", "shell"), "Renamed pane api to shell."),
    ] {
        assert_answers_within_its_deadline("rename", |_| arguments, text).await;
    }
    let slowest = Stub::slowest();
    let result = slowest
        .call("rename", rename("pane", "w1:p9", "shell"))
        .await;
    assert!(common::said(&result).starts_with("Renamed the pane in "));
}
