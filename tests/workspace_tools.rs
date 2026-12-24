//! The tools that organize Herdr, driven by a real MCP client against a stub
//! Herdr.

mod support;

use std::time::Duration;

use herdr_parrot::{Parrot, herdr::HerdrClient};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
};
use serde_json::{Value, json};
use support::fake_herdr::{FakeHerdr, Reply};

/// A Herdr whose snapshot is the one recorded from Herdr 0.7.5.
fn recorded_herdr() -> FakeHerdr {
    let snapshot: Value = serde_json::from_str(include_str!("fixtures/snapshot.json")).unwrap();
    herdr_with(snapshot)
}

fn herdr_with(snapshot: Value) -> FakeHerdr {
    FakeHerdr::start(move |request| match request["method"].as_str() {
        Some("session.snapshot") => Reply::Result(snapshot.clone()),
        _ => Reply::Error {
            code: "invalid_request",
            message: "unexpected method",
        },
    })
    .unwrap()
}

/// Calls one tool on a fresh connection.
async fn call(herdr: &FakeHerdr, tool: &'static str, arguments: Value) -> CallToolResult {
    let parrot = Parrot::new(HerdrClient::new(herdr.socket()), Duration::from_secs(5));
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server =
        tokio::spawn(async move { anyhow::Ok(parrot.serve(server_io).await?.waiting().await?) });
    let client = ().serve(client_io).await.unwrap();
    let Value::Object(arguments) = arguments else {
        panic!("arguments must be an object: {arguments}");
    };
    let result = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap();
    client.cancel().await.unwrap();
    server.await.unwrap().unwrap();
    result
}

fn assert_says(result: &CallToolResult, text: &str, is_error: bool) {
    assert_eq!(result.content.len(), 1, "{result:?}");
    assert_eq!(result.content[0].as_text().unwrap().text, text);
    assert_eq!(result.is_error, Some(is_error), "{result:?}");
}

const PERGAMINI: &str = "\
workspace pergamini (id w1)
  tab editor (id w1:t1)
    pane api (id w1:p1): no agent
    unlabeled pane (id w1:p2): claude agent with no agreed name, blocked
    pane runner (id w1:p3): claude agent backend, working
  unlabeled tab (id w1:t3)
    pane logs (id w1:p5): no agent
    pane logs (id w1:p8): no agent
    unlabeled pane (id w1:p9): no agent
  tab tests (id w1:t4)
    unlabeled pane (id w1:p6): claude agent runner, idle
    pane tests (id w1:p7): no agent";

const THE_REST: &str = "
workspace Pergamini Docs (id w2)
  unlabeled tab (id w2:t1)
    unlabeled pane (id w2:p1): no agent
workspace pergamini-fix (id w3)
  unlabeled tab (id w3:t1)
    unlabeled pane (id w3:p1): claude agent fixer, idle
workspace pergamini-docs (id w4)
  unlabeled tab (id w4:t1)
    unlabeled pane (id w4:p1): no agent
workspace notes (id w5)
  tab My Notes (id w5:t1)
    unlabeled pane (id w5:p1): no agent
  tab twin (id w5:t2)
    unlabeled pane (id w5:p2): no agent
  tab twin (id w5:t3)
    unlabeled pane (id w5:p3): no agent
workspace notes (id w6)
  unlabeled tab (id w6:t1)
    unlabeled pane (id w6:p1): no agent
unlabeled workspace (id w7)
  unlabeled tab (id w7:t1)
    unlabeled pane (id w7:p1): no agent";

#[tokio::test]
async fn list_shows_everything_open_in_herdr() {
    let herdr = recorded_herdr();
    let everything = format!("{PERGAMINI}{THE_REST}");
    assert_says(&call(&herdr, "list", json!({})).await, &everything, false);
}

#[tokio::test]
async fn list_narrows_to_one_workspace() {
    let herdr = recorded_herdr();
    for workspace in ["pergamini", "w1"] {
        let result = call(&herdr, "list", json!({ "workspace": workspace })).await;
        assert_says(&result, PERGAMINI, false);
    }
}

#[tokio::test]
async fn list_narrows_to_one_tab() {
    let herdr = recorded_herdr();
    for tab in ["tests", "w1:t4"] {
        let arguments = json!({ "workspace": "pergamini", "tab": tab });
        assert_says(
            &call(&herdr, "list", arguments).await,
            "workspace pergamini (id w1)\n  \
               tab tests (id w1:t4)\n    \
                 unlabeled pane (id w1:p6): claude agent runner, idle\n    \
                 pane tests (id w1:p7): no agent",
            false,
        );
    }
}

#[tokio::test]
async fn list_refuses_a_tab_without_its_workspace_before_asking_herdr() {
    let herdr = recorded_herdr();
    let result = call(&herdr, "list", json!({ "tab": "tests" })).await;
    assert_says(&result, "Which workspace is that tab in?", true);
    assert!(herdr.methods().is_empty());
}

#[tokio::test]
async fn list_answers_a_miss_or_a_collision_with_the_choices() {
    let herdr = recorded_herdr();
    let miss = json!({ "workspace": "pergamini", "tab": "tets" });
    assert_says(
        &call(&herdr, "list", miss).await,
        "There's no tab called tets in pergamini. Its tabs: editor (id w1:t1), an unlabeled tab \
         (id w1:t3), and tests (id w1:t4).",
        true,
    );
    assert_says(
        &call(&herdr, "list", json!({ "workspace": "notes" })).await,
        "Two workspaces match notes: notes (id w5) and notes (id w6). Call again with the id of \
         the one meant.",
        true,
    );
}

#[tokio::test]
async fn every_call_reads_herdr_afresh() {
    let herdr = recorded_herdr();
    let parrot = Parrot::new(HerdrClient::new(herdr.socket()), Duration::from_secs(5));
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server =
        tokio::spawn(async move { anyhow::Ok(parrot.serve(server_io).await?.waiting().await?) });
    let client = ().serve(client_io).await.unwrap();
    for _ in 0..2 {
        client
            .call_tool(CallToolRequestParams::new("list"))
            .await
            .unwrap();
    }
    client.cancel().await.unwrap();
    server.await.unwrap().unwrap();
    assert_eq!(herdr.methods(), ["session.snapshot", "session.snapshot"]);
}

#[tokio::test]
async fn list_says_when_nothing_is_open() {
    let empty = json!({
        "type": "session_snapshot",
        "snapshot": { "workspaces": [], "tabs": [], "panes": [], "agents": [] }
    });
    assert_says(
        &call(&herdr_with(empty), "list", json!({})).await,
        "Herdr has no workspaces.",
        false,
    );
}
