//! What the tests of the single tools share: a stub Herdr that answers with
//! replies recorded from a real one, and a real MCP client to call Parrot with.
//! `just update-snapshots` records the replies again.

// Each test binary compiles its own copy and uses only part of it.
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use herdr_parrot::{
    Parrot,
    config::Settings,
    herdr::{DEFAULT_TIMEOUT, HerdrClient},
    mcp::WorkspacePolicy,
};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
};
use serde_json::{Value, json};

use crate::support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
};

pub const NAME_RULE: &str = "Names use lowercase letters, digits, hyphens and underscores, start \
                             with a letter, and have at most 32 characters, like pergamini-logs.";
pub const UNCONFIRMED: &str = "I sent it, but I don't have a confirmation yet.";
pub const REFUSED: Reply = Reply::Error {
    code: "x",
    message: "y",
};

/// The home folder in the recorded replies.
const RECORDED_HOME: &str = "/Users/polly";

/// A reply that cannot be read, so the outcome of the request is unknown.
pub fn garbled() -> Reply {
    Reply::Raw(b"hello\n".to_vec())
}

/// Herdr's recorded reply to `method`.
fn recorded(method: &str) -> Value {
    let text = match method {
        "session.snapshot" => include_str!("../fixtures/snapshot.json"),
        "workspace.create" => include_str!("../fixtures/workspace_create.json"),
        "tab.create" => include_str!("../fixtures/tab_create.json"),
        "pane.split" => include_str!("../fixtures/pane_split.json"),
        "pane.process_info" => include_str!("../fixtures/process_idle.json"),
        "ping" => r#"{ "type": "pong", "version": "0.7.5", "protocol": 17 }"#,
        "agent.list" => r#"{ "type": "agent_list", "agents": [] }"#,
        _ => r#"{ "type": "ok" }"#,
    };
    serde_json::from_str(text).unwrap()
}

/// The recorded reply for a pane where `sleep 100` runs.
pub fn running() -> Reply {
    Reply::Result(serde_json::from_str(include_str!("../fixtures/process_running.json")).unwrap())
}

/// The ids Herdr gave to what it created while the replies were recorded.
pub struct NewIds {
    pub tab: Value,
    pub pane: Value,
}

pub fn new_ids(method: &str) -> NewIds {
    let reply = recorded(method);
    let pane = if method == "pane.split" {
        "pane"
    } else {
        "root_pane"
    };
    NewIds {
        tab: reply[pane]["tab_id"].clone(),
        pane: reply[pane]["pane_id"].clone(),
    }
}

/// A stub Herdr, and the only folder Parrot may open things in, which is where
/// the recorded panes are.
pub struct Stub {
    pub herdr: FakeHerdr,
    home: TempDir,
    pub policy: WorkspacePolicy,
}

impl Stub {
    /// A Herdr that does everything it is asked.
    pub fn willing() -> Self {
        Self::answering([])
    }

    /// A Herdr that answers the given methods in its own way.
    pub fn answering<const N: usize>(special: [(&'static str, Reply); N]) -> Self {
        Self::with(|_| (), special)
    }

    /// As [`answering`](Self::answering), after `change` was made to the
    /// recorded snapshot.
    pub fn with<const N: usize>(
        change: impl FnOnce(&mut Value),
        special: [(&'static str, Reply); N],
    ) -> Self {
        let special = BTreeMap::from(special);
        Self::start(change, move |method, _, usual| {
            special.get(method).cloned().unwrap_or(Reply::Result(usual))
        })
    }

    /// A Herdr that does everything it is asked, and calls `seen` with each
    /// method before answering.
    pub fn watched(seen: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self::start(
            |_| (),
            move |method, _, usual| {
                seen(method);
                Reply::Result(usual)
            },
        )
    }

    /// A Herdr that takes as long for every answer as Parrot is willing to wait.
    pub fn slowest() -> Self {
        let wait = DEFAULT_TIMEOUT
            .checked_sub(Duration::from_millis(1))
            .unwrap();
        Self::start(|_| (), move |_, _, usual| Reply::Slow(wait, usual))
    }

    /// A Herdr whose snapshot shows what was created and renamed before.
    pub fn remembering() -> Self {
        let latest = Mutex::new(None);
        Self::start(
            |_| (),
            move |method, params, usual| {
                let mut latest = latest.lock().unwrap();
                if method == "session.snapshot" {
                    return Reply::Result(latest.get_or_insert(usual).clone());
                }
                // Parrot always takes a snapshot first.
                let snapshot = &mut latest.as_mut().unwrap()["snapshot"];
                Reply::Result(carry_out(snapshot, method, params, usual))
            },
        )
    }

    fn start(
        change: impl FnOnce(&mut Value),
        reply: impl Fn(&str, &Value, Value) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let home = TempDir::new().unwrap();
        // Parrot sends canonical paths, and the temporary folder can be a link.
        let real = fs::canonicalize(home.path()).unwrap();
        for folder in ["pergamini", "notes", "blog"] {
            fs::create_dir_all(real.join("repos").join(folder)).unwrap();
        }
        let snapshot = recorded("session.snapshot").to_string();
        let snapshot = snapshot.replace(RECORDED_HOME, real.to_str().unwrap());
        let mut snapshot: Value = serde_json::from_str(&snapshot).unwrap();
        change(&mut snapshot["snapshot"]);
        let herdr = FakeHerdr::start(move |request| {
            let method = request["method"].as_str().unwrap();
            let usual = match method {
                "session.snapshot" => snapshot.clone(),
                _ => recorded(method),
            };
            reply(method, &request["params"], usual)
        })
        .unwrap();
        let policy = WorkspacePolicy {
            roots: vec![real],
            denied: Vec::new(),
            max_panes: 128,
        };
        Self {
            herdr,
            home,
            policy,
        }
    }

    /// A folder of the stub's home, which exists only if a test or
    /// [`with`](Self::with) made it.
    pub fn folder(&self, name: &str) -> PathBuf {
        self.home().join("repos").join(name)
    }

    pub fn home(&self) -> &Path {
        &self.policy.roots[0]
    }

    pub async fn call(&self, tool: &'static str, arguments: Value) -> CallToolResult {
        self.call_through(HerdrClient::new(self.herdr.socket()), tool, arguments)
            .await
    }

    /// As [`call`](Self::call), with a client of the test's own.
    pub async fn call_through(
        &self,
        client: HerdrClient,
        tool: &'static str,
        arguments: Value,
    ) -> CallToolResult {
        call(self.parrot_through(client), tool, arguments).await
    }

    /// A Parrot for several calls, as the server's requests share one.
    pub fn parrot(&self) -> Parrot {
        self.parrot_through(HerdrClient::new(self.herdr.socket()))
    }

    /// As [`parrot`](Self::parrot), with a client of the test's own.
    pub fn parrot_through(&self, client: HerdrClient) -> Parrot {
        let usual = Duration::from_secs(Settings::default().tool_deadline_secs);
        Parrot::with_policy(client, usual, self.policy.clone())
    }

    /// The requests that change something, in order.
    pub fn commands(&self) -> Vec<(String, Value)> {
        const READS: [&str; 2] = ["session.snapshot", "pane.process_info"];
        self.herdr
            .requests()
            .into_iter()
            .map(|r| {
                (
                    r["method"].as_str().unwrap().to_owned(),
                    r["params"].clone(),
                )
            })
            .filter(|(method, _)| !READS.contains(&method.as_str()))
            .collect()
    }

    #[track_caller]
    pub fn assert_sent<const N: usize>(&self, expected: [(&str, Value); N]) {
        assert_eq!(
            self.commands(),
            expected.map(|(method, params)| (method.to_owned(), params))
        );
    }

    /// Calls `tool` and requires a refusal in these words, with nothing changed.
    pub async fn assert_refuses(&self, tool: &'static str, arguments: Value, text: &str) {
        let result = self.call(tool, arguments.clone()).await;
        assert_eq!(said(&result), text, "{tool} {arguments}");
        assert_eq!(result.is_error, Some(true), "{tool} {arguments}");
        self.assert_sent([]);
    }
}

/// Makes the change `method` asks for in `snapshot`, and returns `reply` with
/// the ids of what is new.
fn carry_out(snapshot: &mut Value, method: &str, params: &Value, mut reply: Value) -> Value {
    if let Some(kind) = method.strip_suffix(".rename") {
        let id = format!("{kind}_id");
        let all = snapshot[format!("{kind}s")].as_array_mut().unwrap();
        let renamed = all.iter_mut().find(|one| one[&id] == params[&id]).unwrap();
        renamed["label"] = params["label"].clone();
        return reply;
    }
    // Far from the recorded ids.
    let number = 100 + snapshot["panes"].as_array().unwrap().len();
    let mut add = |kind: &str, item: Value| {
        let all = snapshot[kind].as_array_mut().unwrap();
        all.push(item);
    };
    let (label, cwd) = (&params["label"], &params["cwd"]);
    let workspace = match method {
        "workspace.create" => {
            let id = json!(format!("w{number}"));
            add("workspaces", json!({ "workspace_id": id, "label": label }));
            id
        }
        // Everything the tests split is in the first workspace.
        _ => json!("w1"),
    };
    let tab = if method == "pane.split" {
        json!("w1:t1")
    } else {
        let id = json!(format!("w1:t{number}"));
        let tab = json!({ "tab_id": id, "workspace_id": workspace, "label": label });
        add("tabs", tab);
        reply["tab"]["tab_id"] = id.clone();
        id
    };
    let pane = json!(format!("w1:p{number}"));
    add(
        "panes",
        json!({ "pane_id": pane, "tab_id": tab, "workspace_id": workspace, "cwd": cwd }),
    );
    let place = if method == "pane.split" {
        "pane"
    } else {
        "root_pane"
    };
    reply[place]["pane_id"] = pane;
    reply
}

/// Makes every call at once, to one Parrot.
pub async fn call_at_once(
    parrot: &Parrot,
    tool: &'static str,
    calls: impl IntoIterator<Item = Value>,
) -> Vec<CallToolResult> {
    let calls: Vec<_> = calls
        .into_iter()
        .map(|arguments| tokio::spawn(call(parrot.clone(), tool, arguments)))
        .collect();
    let mut results = Vec::new();
    for call in calls {
        results.push(call.await.unwrap());
    }
    results
}

/// Requires one call to have succeeded and the others to say `refusal`.
#[track_caller]
pub fn assert_only_one_succeeded(results: &[CallToolResult], refusal: &str) {
    let (done, refused): (Vec<_>, Vec<_>) = results.iter().partition(|r| r.is_error == Some(false));
    assert_eq!(done.len(), 1, "{results:?}");
    for result in refused {
        assert_says(result, refusal, true);
    }
}

/// Requires each `unknown` input, added to `valid` ones, to be refused by name
/// before Herdr is asked anything.
pub async fn assert_refuses_unknown_inputs<const N: usize>(
    tool: &'static str,
    valid: impl Fn(&Stub) -> Value,
    unknown: [(&str, Value); N],
) {
    let stub = Stub::willing();
    for (name, value) in unknown {
        let mut arguments = valid(&stub);
        arguments[name] = value;
        let text = format!("{tool} doesn't take {name}.");
        stub.assert_refuses(tool, arguments, &text).await;
    }
    assert!(stub.herdr.methods().is_empty());
    // Without them the same call goes through.
    let result = stub.call(tool, valid(&stub)).await;
    assert_eq!(result.is_error, Some(false), "{result:?}");
}

/// Calls one tool on a fresh connection.
pub async fn call(parrot: Parrot, tool: &'static str, arguments: Value) -> CallToolResult {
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

/// Requires `tool` to succeed when every Herdr call takes as long as it may.
///
/// Call it under paused time. It knows neither the number of calls nor the
/// deadline: a tool that makes more calls than its deadline has room for gets
/// cut off, and then it cannot answer `text`.
pub async fn assert_answers_within_its_deadline(
    tool: &'static str,
    arguments: impl FnOnce(&Stub) -> Value,
    text: &str,
) {
    let stub = Stub::slowest();
    let arguments = arguments(&stub);
    assert_says(&stub.call(tool, arguments).await, text, false);
}

pub fn said(result: &CallToolResult) -> &str {
    assert_eq!(result.content.len(), 1, "{result:?}");
    &result.content[0].as_text().unwrap().text
}

#[track_caller]
pub fn assert_says(result: &CallToolResult, text: &str, is_error: bool) {
    assert_eq!(said(result), text);
    assert_eq!(result.is_error, Some(is_error), "{result:?}");
}

/// `base` with some keys replaced, or removed when the change is null.
pub fn with(mut base: Value, changes: Value) -> Value {
    let Value::Object(changes) = changes else {
        panic!("changes must be an object: {changes}");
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

/// Requires the schema of `tool` to ask for these inputs, and to list the kinds.
pub async fn assert_schema(tool: &str, required: Value, kinds: Value) -> Value {
    let parrot = Parrot::new(HerdrClient::new("/nonexistent"), Duration::from_secs(5));
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server =
        tokio::spawn(async move { anyhow::Ok(parrot.serve(server_io).await?.waiting().await?) });
    let client = ().serve(client_io).await.unwrap();
    let tools = client.list_all_tools().await.unwrap();
    client.cancel().await.unwrap();
    server.await.unwrap().unwrap();
    let tool = tools.iter().find(|t| t.name == tool).unwrap();
    let schema = json!(tool.input_schema);
    assert_eq!(schema["required"], required);
    assert_eq!(schema["properties"]["kind"]["enum"], kinds);
    assert_eq!(schema["additionalProperties"], false);
    schema
}
