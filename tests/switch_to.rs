//! `switch_to`, driven by a real MCP client against a stub Herdr.

mod common;
mod support;

use common::{
    Stub, UNCONFIRMED, assert_answers_within_its_deadline, assert_refuses_unknown_inputs,
    assert_says, assert_schema, garbled, running, said, with,
};
use serde_json::{Value, json};

fn switch_to(kind: &str, target: &str) -> Value {
    let base = json!({ "kind": kind, "target": target });
    match kind {
        "workspace" => base,
        _ => with(base, json!({ "workspace": "pergamini" })),
    }
}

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
        // Its agent has no name, so it is called by what runs in it.
        (
            "pane",
            "w1:p2",
            "pane.focus",
            json!({ "pane_id": "w1:p2" }),
            "The pane running `sleep 100` in tab editor of workspace pergamini is in front.",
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
        let stub = Stub::answering([("pane.process_info", running())]);
        let result = stub.call("switch_to", switch_to(kind, target)).await;
        assert_says(&result, text, false);
        stub.assert_sent([(method, params)]);
    }
}

#[tokio::test]
async fn a_new_name_resolves_from_then_on() {
    let stub = Stub::with(|s| s["tabs"][2]["label"] = json!("checks"), []);
    stub.call("switch_to", switch_to("tab", "checks")).await;
    stub.assert_sent([("tab.focus", json!({ "tab_id": "w1:t4" }))]);
}

#[tokio::test]
async fn an_input_that_is_missing_wrong_or_out_of_place_is_refused_in_words() {
    let stub = Stub::willing();
    let tab = |changes| with(switch_to("tab", "tests"), changes);
    let which = "Which workspace? I need it for that.";
    for (arguments, text) in [
        (json!({}), "I need the kind for that."),
        (
            tab(json!({ "target": null })),
            "I need the target for that.",
        ),
        (tab(json!({ "target": "" })), "I need the target for that."),
        (tab(json!({ "workspace": null })), which),
        (tab(json!({ "workspace": "" })), which),
        (tab(json!({ "kind": "agent", "workspace": null })), which),
        (
            tab(json!({ "kind": "window" })),
            "Kind can be workspace, tab, pane or agent.",
        ),
        (tab(json!({ "target": 2 })), "The target has to be text."),
        (
            tab(json!({ "kind": "workspace" })),
            "A workspace isn't inside another one, so leave that other workspace out.",
        ),
    ] {
        stub.assert_refuses("switch_to", arguments, text).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn an_input_that_switch_to_does_not_know_refuses_the_whole_call() {
    let valid = |_: &Stub| switch_to("pane", "api");
    let unknown = [("tab", json!("tests")), ("focus", json!(true))];
    assert_refuses_unknown_inputs("switch_to", valid, unknown).await;
}

#[tokio::test]
async fn the_schema_still_tells_clients_what_to_send() {
    let kinds = json!(["workspace", "tab", "pane", "agent"]);
    assert_schema("switch_to", json!(["kind", "target"]), kinds).await;
}

#[tokio::test]
async fn a_miss_or_a_collision_changes_nothing() {
    let stub = Stub::willing();
    for (arguments, text) in [
        (
            switch_to("pane", "logs"),
            "Two panes in pergamini match logs: logs (id w1:p5, unlabeled tab w1:t3, no agent) \
             and logs (id w1:p8, unlabeled tab w1:t3, no agent). Call again with the id of the \
             one meant.",
        ),
        (
            switch_to("tab", "tets"),
            "There's no tab called tets in pergamini. Its tabs: editor (id w1:t1), an unlabeled \
             tab (id w1:t3), and tests (id w1:t4).",
        ),
    ] {
        stub.assert_refuses("switch_to", arguments, text).await;
    }
}

#[tokio::test]
async fn an_unanswered_switch_is_reported_as_sent() {
    for (kind, target, method) in [
        ("workspace", "pergamini", "workspace.focus"),
        ("tab", "tests", "tab.focus"),
        ("pane", "api", "pane.focus"),
        ("agent", "backend", "agent.focus"),
    ] {
        let stub = Stub::answering([(method, garbled())]);
        let result = stub.call("switch_to", switch_to(kind, target)).await;
        assert_says(&result, UNCONFIRMED, false);
    }
}

#[tokio::test(start_paused = true)]
async fn switch_to_answers_within_its_deadline_however_slow_herdr_is() {
    for (kind, target, text) in [
        ("workspace", "pergamini", "Pergamini is in front."),
        ("tab", "tests", "Tab tests in pergamini is in front."),
        ("pane", "api", "Pane api in tab editor is in front."),
        (
            "agent",
            "backend",
            "The backend agent in tab editor is in front.",
        ),
    ] {
        let arguments = switch_to(kind, target);
        assert_answers_within_its_deadline("switch_to", |_| arguments, text).await;
    }
    // The pane has no label, which takes one more request to describe.
    let result = Stub::slowest()
        .call("switch_to", switch_to("pane", "w1:p9"))
        .await;
    let text = said(&result);
    assert!(text.starts_with("The pane in "), "{text}");
    assert!(text.ends_with(" is in front."), "{text}");
}
