//! `list`, driven by a real MCP client against a stub Herdr.

mod common;
mod support;

use std::time::Duration;

use common::{
    Stub, assert_answers_within_its_deadline, assert_refuses_unknown_inputs, assert_says,
};
use herdr_parrot::{Parrot, herdr::HerdrClient};
use rmcp::{ServiceExt, model::CallToolRequestParams};
use serde_json::json;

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
    let stub = Stub::willing();
    let everything = format!("{PERGAMINI}{THE_REST}");
    assert_says(&stub.call("list", json!({})).await, &everything, false);
}

#[tokio::test]
async fn list_narrows_to_one_workspace() {
    let stub = Stub::willing();
    for workspace in ["pergamini", "w1"] {
        let result = stub.call("list", json!({ "workspace": workspace })).await;
        assert_says(&result, PERGAMINI, false);
    }
}

#[tokio::test]
async fn list_narrows_to_one_tab() {
    let stub = Stub::willing();
    for tab in ["tests", "w1:t4"] {
        let arguments = json!({ "workspace": "pergamini", "tab": tab });
        assert_says(
            &stub.call("list", arguments).await,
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
    let stub = Stub::willing();
    let result = stub.call("list", json!({ "tab": "tests" })).await;
    assert_says(&result, "Which workspace is that tab in?", true);
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test]
async fn list_answers_a_miss_or_a_collision_with_the_choices() {
    let stub = Stub::willing();
    let miss = json!({ "workspace": "pergamini", "tab": "tets" });
    assert_says(
        &stub.call("list", miss).await,
        "There's no tab called tets in pergamini. Its tabs: editor (id w1:t1), an unlabeled tab \
         (id w1:t3), and tests (id w1:t4).",
        true,
    );
    assert_says(
        &stub.call("list", json!({ "workspace": "notes" })).await,
        "Two workspaces match notes: notes (id w5) and notes (id w6). Call again with the id of \
         the one meant.",
        true,
    );
}

#[tokio::test]
async fn every_call_reads_herdr_afresh() {
    let stub = Stub::willing();
    let parrot = Parrot::new(
        HerdrClient::new(stub.herdr.socket()),
        Duration::from_secs(5),
    );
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
    assert_eq!(
        stub.herdr.methods(),
        ["session.snapshot", "session.snapshot"]
    );
}

#[tokio::test]
async fn list_says_when_nothing_is_open() {
    let stub = Stub::with(
        |s| *s = json!({ "workspaces": [], "tabs": [], "panes": [], "agents": [] }),
        [],
    );
    let result = stub.call("list", json!({})).await;
    assert_says(&result, "Herdr has no workspaces.", false);
}

#[tokio::test]
async fn an_input_that_list_does_not_know_refuses_the_whole_call() {
    let valid = |_: &Stub| json!({ "workspace": "pergamini" });
    let unknown = [("pane", json!("api")), ("kind", json!("tab"))];
    assert_refuses_unknown_inputs("list", valid, unknown).await;
}

#[tokio::test]
async fn a_blank_filter_counts_as_missing() {
    let stub = Stub::willing();
    let result = stub
        .call("list", json!({ "workspace": "", "tab": " " }))
        .await;
    assert_says(&result, &format!("{PERGAMINI}{THE_REST}"), false);
    let arguments = json!({ "workspace": "pergamini", "tab": "" });
    assert_says(&stub.call("list", arguments).await, PERGAMINI, false);
    let arguments = json!({ "workspace": "", "tab": "tests" });
    let text = "Which workspace is that tab in?";
    stub.assert_refuses("list", arguments, text).await;
}

#[tokio::test]
async fn a_filter_that_is_not_text_is_refused_in_words() {
    let stub = Stub::willing();
    for (arguments, text) in [
        (json!({ "workspace": 1 }), "The workspace has to be text."),
        (
            json!({ "workspace": "pergamini", "tab": 2 }),
            "The tab has to be text.",
        ),
    ] {
        stub.assert_refuses("list", arguments, text).await;
    }
    assert!(stub.herdr.methods().is_empty());
}

#[tokio::test(start_paused = true)]
async fn list_answers_within_its_deadline_however_slow_herdr_is() {
    let arguments = json!({ "workspace": "pergamini" });
    assert_answers_within_its_deadline("list", |_| arguments, PERGAMINI).await;
}
