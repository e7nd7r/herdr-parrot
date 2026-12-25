//! The MCP handler, driven by a real MCP client over an in-memory pipe.

mod common;
mod support;

use std::{fs, io, os::unix::fs::PermissionsExt, time::Duration};

use herdr_parrot::{
    Parrot,
    herdr::{HerdrClient, HerdrError},
    mcp::{Done, Tool, ToolError, ToolHerdr, ToolRunner},
};
use rmcp::{
    RoleClient, ServerHandler, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, ServerCapabilities, ServerConfig},
    service::RunningService,
    tool, tool_handler, tool_router,
};
use serde_json::{Value, json};
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
};
use tokio::task::JoinHandle;

const GENEROUS: Duration = Duration::from_secs(5);
const SHORT: Duration = Duration::from_millis(50);
const UNCONFIRMED: &str = "I sent it, but I don't have a confirmation yet.";
const TOO_LONG: &str = "That took too long, so I stopped waiting.";

/// A client connected to a handler running in its own task.
struct Session {
    client: RunningService<RoleClient, ()>,
    server: JoinHandle<anyhow::Result<()>>,
}

impl Session {
    async fn start(handler: impl ServerHandler) -> Self {
        let (server_io, client_io) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            handler.serve(server_io).await?.waiting().await?;
            Ok(())
        });
        Self {
            client: ().serve(client_io).await.unwrap(),
            server,
        }
    }

    async fn call(&self, tool: &'static str) -> CallToolResult {
        self.client
            .call_tool(CallToolRequestParams::new(tool))
            .await
            .unwrap()
    }

    /// Closes the client and requires the server to end by itself, without an
    /// error; aborting its task would hide a failure or a hang.
    async fn finish(self) {
        self.client.cancel().await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(1), self.server).await;
        assert!(
            matches!(ended, Ok(Ok(Ok(())))),
            "server did not end cleanly: {ended:?}"
        );
    }
}

fn text(result: &CallToolResult) -> &str {
    assert_eq!(result.content.len(), 1, "{result:?}");
    &result.content[0].as_text().unwrap().text
}

fn assert_spoken(result: &CallToolResult, sentence: &str, is_error: bool) {
    assert_eq!(text(result), sentence);
    assert_eq!(result.is_error, Some(is_error), "{result:?}");
}

/// A Herdr on `protocol` with `agents` agents.
fn healthy(protocol: u32, agents: usize) -> impl Fn(&Value) -> Reply + Send + Sync + 'static {
    move |request| match request["method"].as_str() {
        Some("ping") => {
            Reply::Result(json!({ "type": "pong", "version": "0.7.5", "protocol": protocol }))
        }
        Some("agent.list") => {
            let agent = json!({ "pane_id": "w1:p1", "agent": "claude", "agent_status": "idle" });
            Reply::Result(json!({ "type": "agent_list", "agents": vec![agent; agents] }))
        }
        _ => Reply::Error {
            code: "invalid_request",
            message: "unexpected method",
        },
    }
}

/// Calls `parrot_status` once with a client for the given Herdr.
async fn status_with(herdr: HerdrClient, deadline: Duration) -> CallToolResult {
    let session = Session::start(Parrot::new(herdr, deadline)).await;
    let result = session.call("parrot_status").await;
    session.finish().await;
    result
}

async fn status_of(herdr: &FakeHerdr) -> CallToolResult {
    status_with(HerdrClient::new(herdr.socket()), GENEROUS).await
}

#[tokio::test]
async fn initialize_reports_identity_and_instructions() {
    let session = Session::start(Parrot::new(HerdrClient::new("/nonexistent"), GENEROUS)).await;

    let info = session.client.peer_info().unwrap();
    assert_eq!(
        info.server_info.as_ref().unwrap().name,
        env!("CARGO_PKG_NAME")
    );
    let instructions = info.instructions.as_deref().unwrap();
    for rule in [
        "Herdr Parrot controls coding agents",
        "never read out ids, paths or code",
        "propose one and ask",
        "Never rename an agent without asking",
    ] {
        assert!(
            instructions.contains(rule),
            "{rule:?} missing from {instructions:?}"
        );
    }

    session.finish().await;
}

#[tokio::test]
async fn clients_see_what_each_tool_may_change() {
    let session = Session::start(Parrot::new(HerdrClient::new("/nonexistent"), GENEROUS)).await;

    let tools = session.client.list_all_tools().await.unwrap();
    let hints: Vec<_> = tools
        .iter()
        .map(|tool| {
            let hints = tool.annotations.as_ref();
            (
                tool.name.as_ref(),
                hints.and_then(|a| a.read_only_hint),
                hints.and_then(|a| a.destructive_hint),
            )
        })
        .collect();
    // Without a hint, a client has to assume that a tool destroys something.
    assert_eq!(
        hints,
        [
            ("create", None, Some(false)),
            ("list", Some(true), None),
            ("parrot_status", Some(true), None),
            ("rename", None, Some(false)),
            ("switch_to", None, Some(false)),
        ]
    );

    session.finish().await;
}

#[tokio::test]
async fn the_schemas_accept_only_the_inputs_they_list() {
    let session = Session::start(Parrot::new(HerdrClient::new("/nonexistent"), GENEROUS)).await;
    let tools = session.client.list_all_tools().await.unwrap();
    for (tool, inputs) in [
        (
            "create",
            &[
                "direction",
                "in",
                "in_kind",
                "kind",
                "name",
                "pane_name",
                "path",
                "percent",
                "workspace",
            ][..],
        ),
        ("list", &["tab", "workspace"]),
        ("rename", &["kind", "new_name", "target", "workspace"]),
        ("switch_to", &["kind", "target", "workspace"]),
    ] {
        let schema = tools.iter().find(|t| t.name == tool).unwrap();
        let schema = json!(schema.input_schema);
        assert_eq!(schema["additionalProperties"], false, "{tool}");
        let mut listed: Vec<_> = schema["properties"].as_object().unwrap().keys().collect();
        listed.sort();
        assert_eq!(listed, inputs, "{tool}");
    }
    session.finish().await;
}

#[tokio::test]
async fn status_speaks_version_protocol_and_agent_count() {
    for (protocol, agents, sentence) in [
        (
            17,
            8,
            "Herdr 0.7.5 is reachable on protocol 17, with 8 agents.",
        ),
        (
            19,
            1,
            "Herdr 0.7.5 is reachable on protocol 19, with 1 agent.",
        ),
        (
            17,
            0,
            "Herdr 0.7.5 is reachable on protocol 17, with no agents.",
        ),
    ] {
        let herdr = FakeHerdr::start(healthy(protocol, agents)).unwrap();
        assert_spoken(&status_of(&herdr).await, sentence, false);
        assert_eq!(herdr.methods(), ["ping", "agent.list"]);
    }
}

#[tokio::test]
async fn status_refuses_an_older_protocol_without_asking_for_agents() {
    let herdr = FakeHerdr::start(healthy(16, 8)).unwrap();
    assert_spoken(
        &status_of(&herdr).await,
        "This Herdr is too old; Parrot needs protocol 17 or newer and found 16.",
        true,
    );
    assert_eq!(herdr.methods(), ["ping"]);
}

#[tokio::test]
async fn each_herdr_error_is_a_spoken_tool_error() {
    let dir = TempDir::new().unwrap();
    let absent = HerdrClient::new(dir.path().join("absent.sock"));
    assert_spoken(
        &status_with(absent, GENEROUS).await,
        "Herdr isn't running on the laptop.",
        true,
    );

    let locked = FakeHerdr::start(healthy(17, 1)).unwrap();
    fs::set_permissions(locked.socket(), fs::Permissions::from_mode(0o000)).unwrap();
    assert_spoken(
        &status_of(&locked).await,
        "Parrot couldn't talk to Herdr.",
        true,
    );

    let silent = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let impatient = HerdrClient::new(silent.socket()).with_timeout(SHORT);
    assert_spoken(
        &status_with(impatient, GENEROUS).await,
        "Herdr didn't answer in time.",
        true,
    );

    let garbled = FakeHerdr::start(|_| Reply::Raw(b"hello\n".to_vec())).unwrap();
    assert_spoken(
        &status_of(&garbled).await,
        "Herdr sent an answer Parrot couldn't read.",
        true,
    );

    let refusing = FakeHerdr::start(|_| Reply::Error {
        code: "x",
        message: "w1:p1",
    })
    .unwrap();
    assert_spoken(
        &status_of(&refusing).await,
        "Herdr refused that request.",
        true,
    );
}

#[tokio::test]
async fn read_only_tool_past_its_deadline_says_so() {
    let herdr = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let client = HerdrClient::new(herdr.socket()).with_timeout(GENEROUS);
    assert_spoken(&status_with(client, SHORT).await, TOO_LONG, true);
}

/// A tool made of a closure.
struct Body<F> {
    deadline: Option<Duration>,
    run: F,
}

fn body<F>(run: F) -> Body<F> {
    Body {
        deadline: None,
        run,
    }
}

impl<F, R> Tool for Body<F>
where
    F: FnOnce(ToolHerdr) -> R + Send,
    R: Future<Output = Result<String, ToolError>> + Send,
{
    const NAME: &'static str = "prompt";

    fn deadline(&self, usual: Duration) -> Duration {
        self.deadline.unwrap_or(usual)
    }

    type Request = ();

    fn check(&self) -> Result<(), ToolError> {
        Ok(())
    }

    async fn run(self, (): (), herdr: ToolHerdr) -> Result<Done, ToolError> {
        (self.run)(herdr).await.map(Done::Full)
    }
}

/// A handler with one tool that changes something in Herdr.
#[derive(Clone)]
struct Prompter {
    tools: ToolRunner,
}

#[tool_router]
impl Prompter {
    #[tool(description = "Prompts an agent")]
    async fn prompt(&self) -> CallToolResult {
        self.tools
            .run(body(async |herdr: ToolHerdr| {
                herdr.command::<_, Value>("agent.prompt", json!({})).await?;
                Ok("Sent.".to_owned())
            }))
            .await
    }
}

#[tool_handler]
impl ServerHandler for Prompter {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

async fn prompt(herdr: HerdrClient, deadline: Duration) -> CallToolResult {
    let session = Session::start(Prompter {
        tools: ToolRunner::new(herdr, deadline),
    })
    .await;
    let result = session.call("prompt").await;
    session.finish().await;
    result
}

#[tokio::test]
async fn side_effect_tool_past_its_deadline_after_writing_is_unconfirmed() {
    let herdr = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let client = HerdrClient::new(herdr.socket()).with_timeout(GENEROUS);

    assert_spoken(
        &prompt(client, Duration::from_millis(200)).await,
        UNCONFIRMED,
        false,
    );
    assert_eq!(herdr.methods(), ["agent.prompt"]);
}

#[tokio::test]
async fn side_effect_call_that_fails_after_writing_is_unconfirmed() {
    let silent = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let impatient = HerdrClient::new(silent.socket()).with_timeout(Duration::from_millis(200));
    assert_spoken(&prompt(impatient, GENEROUS).await, UNCONFIRMED, false);

    let garbled = FakeHerdr::start(|_| Reply::Raw(b"hello\n".to_vec())).unwrap();
    let client = HerdrClient::new(garbled.socket());
    assert_spoken(&prompt(client, GENEROUS).await, UNCONFIRMED, false);

    // A connection reset cannot be produced reliably on every platform, so the
    // error is raised by hand after a real write.
    let herdr = FakeHerdr::start(|_| Reply::Result(json!({}))).unwrap();
    let client = HerdrClient::new(herdr.socket());
    let result = ToolRunner::new(client, GENEROUS)
        .run(body(async |herdr: ToolHerdr| {
            herdr.command::<_, Value>("agent.prompt", json!({})).await?;
            Err(HerdrError::Io(io::ErrorKind::ConnectionReset.into()).into())
        }))
        .await;
    assert_spoken(&result, UNCONFIRMED, false);
}

#[tokio::test]
async fn side_effect_tool_reports_a_definite_failure_as_an_error() {
    let dir = TempDir::new().unwrap();
    let absent = HerdrClient::new(dir.path().join("absent.sock"));
    assert_spoken(
        &prompt(absent, GENEROUS).await,
        "Herdr isn't running on the laptop.",
        true,
    );

    let refusing = FakeHerdr::start(|_| Reply::Error {
        code: "x",
        message: "y",
    })
    .unwrap();
    let client = HerdrClient::new(refusing.socket());
    assert_spoken(
        &prompt(client, GENEROUS).await,
        "Herdr refused that request.",
        true,
    );
}

#[tokio::test]
async fn a_lookup_that_fails_before_the_side_effect_never_claims_it_was_sent() {
    let herdr = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let client = HerdrClient::new(herdr.socket()).with_timeout(SHORT);
    let tools = ToolRunner::new(client.clone(), GENEROUS);
    // An earlier run's unconfirmed command must not colour the next run.
    let earlier = tools
        .run(body(async |herdr: ToolHerdr| {
            Ok(herdr.command("agent.prompt", json!({})).await?)
        }))
        .await;
    assert_spoken(&earlier, UNCONFIRMED, false);

    let lookup_first = async |herdr: ToolHerdr| {
        herdr.call::<_, Value>("agent.list", json!({})).await?;
        herdr.command::<_, Value>("agent.prompt", json!({})).await?;
        Ok("Sent.".to_owned())
    };
    let result = tools.run(body(lookup_first)).await;
    assert_spoken(&result, "Herdr didn't answer in time.", true);

    let impatient = ToolRunner::new(client.with_timeout(GENEROUS), SHORT);
    let result = impatient.run(body(lookup_first)).await;
    assert_spoken(&result, TOO_LONG, true);
}

#[tokio::test]
async fn a_refusal_is_said_as_it_is_even_after_a_command_went_out() {
    const REFUSAL: &str = "I made the pane, but couldn't name it.";
    let herdr = FakeHerdr::start(|_| Reply::Result(json!({}))).unwrap();
    let tools = ToolRunner::new(HerdrClient::new(herdr.socket()), GENEROUS);

    let before = tools
        .run(body(async |_: ToolHerdr| {
            Err(ToolError::refused("test", REFUSAL))
        }))
        .await;
    assert_spoken(&before, REFUSAL, true);
    assert!(herdr.methods().is_empty());

    let after = tools
        .run(body(async |herdr: ToolHerdr| {
            herdr.command::<_, Value>("agent.prompt", json!({})).await?;
            Err(ToolError::refused("test", REFUSAL))
        }))
        .await;
    assert_spoken(&after, REFUSAL, true);
    assert_eq!(herdr.methods(), ["agent.prompt"]);
}

#[tokio::test]
async fn a_tool_with_its_own_deadline_ignores_the_usual_one() {
    let slow = |deadline| Body {
        deadline: Some(deadline),
        run: async |_: ToolHerdr| {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok("Done.".to_owned())
        },
    };
    let impatient = ToolRunner::new(HerdrClient::new("/nonexistent"), SHORT);
    let result = impatient.run(slow(GENEROUS)).await;
    assert_spoken(&result, "Done.", false);

    let patient = ToolRunner::new(HerdrClient::new("/nonexistent"), GENEROUS);
    let result = patient.run(slow(SHORT)).await;
    assert_spoken(&result, TOO_LONG, true);
}

#[tokio::test(start_paused = true)]
async fn status_answers_within_its_deadline_however_slow_herdr_is() {
    common::assert_answers_within_its_deadline(
        "parrot_status",
        |_| json!({}),
        "Herdr 0.7.5 is reachable on protocol 17, with no agents.",
    )
    .await;
}
