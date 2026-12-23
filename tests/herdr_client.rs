//! The Herdr client against a scripted Unix socket.

mod support;

use std::{fs, io, os::unix::fs::PermissionsExt, time::Duration};

use herdr_parrot::herdr::{HerdrClient, HerdrError, HerdrInfo};
use serde_json::{Value, json};
use support::{
    TempDir,
    fake_herdr::{FakeHerdr, Reply},
};

/// Far beyond what a local exchange needs: a test that expects something other
/// than `Timeout` fails visibly if the client waits for the deadline instead.
const GENEROUS: Duration = Duration::from_secs(5);

fn client(herdr: &FakeHerdr) -> HerdrClient {
    HerdrClient::new(herdr.socket()).with_timeout(GENEROUS)
}

async fn call(client: &HerdrClient) -> Result<Value, HerdrError> {
    client.call("agent.list", json!({})).await
}

/// The outcome of one call against a fake that sends exactly `bytes`.
async fn call_with_raw_reply(bytes: impl Into<Vec<u8>>) -> Result<Value, HerdrError> {
    let bytes = bytes.into();
    let herdr = FakeHerdr::start(move |_| Reply::Raw(bytes.clone())).unwrap();
    call(&client(&herdr)).await
}

#[tokio::test]
async fn successful_call_sends_method_and_params_and_decodes_the_result() {
    let herdr = FakeHerdr::start(|_| Reply::Result(json!({ "agents": [] }))).unwrap();

    let result: Value = client(&herdr)
        .call("agent.get", json!({ "target": "backend" }))
        .await
        .unwrap();

    assert_eq!(result, json!({ "agents": [] }));
    let requests = herdr.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "agent.get");
    assert_eq!(requests[0]["params"], json!({ "target": "backend" }));
    assert!(
        requests[0]["id"].is_string(),
        "Herdr's ids are strings: {}",
        requests[0]
    );
}

#[tokio::test]
async fn ping_reports_version_and_protocol() {
    let herdr = FakeHerdr::start(|_| {
        Reply::Result(json!({
            "type": "pong", "version": "0.7.5", "protocol": 17,
            "capabilities": { "live_handoff": true },
        }))
    })
    .unwrap();

    let info = client(&herdr).ping().await.unwrap();

    assert_eq!(
        info,
        HerdrInfo {
            version: "0.7.5".into(),
            protocol: 17
        }
    );
    assert_eq!(herdr.methods(), ["ping"]);
}

#[tokio::test]
async fn each_call_opens_its_own_connection_with_a_new_id_and_never_pings() {
    let herdr = FakeHerdr::start(|_| Reply::Result(json!({}))).unwrap();
    let client = client(&herdr);

    call(&client).await.unwrap();
    call(&client).await.unwrap();

    // The fake reads one request per connection, so two requests are two connections.
    assert_eq!(herdr.methods(), ["agent.list", "agent.list"]);
    let requests = herdr.requests();
    assert_ne!(requests[0]["id"], requests[1]["id"]);
}

#[tokio::test]
async fn missing_socket_is_not_running() {
    let dir = TempDir::new().unwrap();
    let result = call(&HerdrClient::new(dir.path().join("absent.sock"))).await;
    assert!(matches!(result, Err(HerdrError::NotRunning)), "{result:?}");
}

#[tokio::test]
async fn refused_connection_is_not_running() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("stale.sock");
    // The socket file outlives its listener, as after a Herdr crash.
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());

    let result = call(&HerdrClient::new(path)).await;
    assert!(matches!(result, Err(HerdrError::NotRunning)), "{result:?}");
}

#[tokio::test]
async fn permission_error_on_the_socket_is_io() {
    let herdr = FakeHerdr::start(|_| Reply::Result(json!({}))).unwrap();
    fs::set_permissions(herdr.socket(), fs::Permissions::from_mode(0o000)).unwrap();

    let result = call(&client(&herdr)).await;
    assert!(
        matches!(&result, Err(HerdrError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied),
        "{result:?}"
    );
}

#[tokio::test]
async fn silence_is_a_timeout() {
    let herdr = FakeHerdr::start(|_| Reply::RawThenHang(Vec::new())).unwrap();
    let client = HerdrClient::new(herdr.socket()).with_timeout(Duration::from_millis(50));

    let result = call(&client).await;
    assert!(matches!(result, Err(HerdrError::Timeout)), "{result:?}");
}

#[tokio::test]
async fn error_reply_is_remote() {
    let herdr = FakeHerdr::start(|_| Reply::Error {
        code: "agent_not_found",
        message: "no such agent",
    })
    .unwrap();

    let result = call(&client(&herdr)).await;
    assert!(
        matches!(&result, Err(HerdrError::Remote { code, message })
            if code == "agent_not_found" && message == "no such agent"),
        "{result:?}"
    );
}

#[tokio::test]
async fn error_reply_with_an_empty_id_is_remote() {
    // Herdr's answer to a request it cannot parse, when it never learned the id.
    let result = call_with_raw_reply(
        "{\"id\":\"\",\"error\":{\"code\":\"invalid_request\",\"message\":\"unknown variant\"}}\n",
    )
    .await;
    assert!(
        matches!(&result, Err(HerdrError::Remote { code, .. }) if code == "invalid_request"),
        "{result:?}"
    );
}

#[tokio::test]
async fn unexpected_replies_are_malformed() {
    for (case, reply) in [
        ("not JSON", "hello\n"),
        ("empty line", "\n"),
        ("closed without a byte", ""),
        ("neither result nor error", "{\"id\":\"1\"}\n"),
        (
            "result with another id",
            "{\"id\":\"other\",\"result\":{}}\n",
        ),
        ("result with an empty id", "{\"id\":\"\",\"result\":{}}\n"),
        (
            "error with another id",
            "{\"id\":\"other\",\"error\":{\"code\":\"c\",\"message\":\"m\"}}\n",
        ),
    ] {
        let result = call_with_raw_reply(reply).await;
        assert!(
            matches!(result, Err(HerdrError::Malformed(_))),
            "{case}: {result:?}"
        );
    }
}

#[tokio::test]
async fn result_of_the_wrong_shape_is_malformed_and_does_not_quote_the_reply() {
    let herdr =
        FakeHerdr::start(|_| Reply::Result(json!({ "version": 1, "protocol": "PANE-TEXT" })))
            .unwrap();

    let error = client(&herdr).ping().await.unwrap_err();

    assert!(matches!(error, HerdrError::Malformed(_)), "{error:?}");
    // The error goes to the log, where pane text must never appear.
    assert!(!format!("{error} {error:?}").contains("PANE-TEXT"));
}

#[tokio::test]
async fn end_of_stream_before_a_newline_is_malformed() {
    // Valid JSON, but the missing newline means the reply may be cut short.
    let herdr = FakeHerdr::start(|request| {
        Reply::Raw(
            json!({ "id": request["id"], "result": {} })
                .to_string()
                .into_bytes(),
        )
    })
    .unwrap();

    let result = call(&client(&herdr)).await;
    assert!(
        matches!(result, Err(HerdrError::Malformed(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn reply_over_the_cap_is_malformed_without_waiting_for_the_timeout() {
    // The peer keeps the connection open, so only the cap can end the read.
    let herdr = FakeHerdr::start(|_| Reply::RawThenHang(vec![b'x'; 4096])).unwrap();
    let client = client(&herdr).with_max_reply_bytes(1024);

    let result = call(&client).await;
    assert!(
        matches!(result, Err(HerdrError::Malformed(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn reply_of_exactly_the_cap_is_accepted() {
    let herdr = FakeHerdr::start(|_| Reply::Result(json!("polly"))).unwrap();
    let expected_len = "{\"id\":\"1\",\"result\":\"polly\"}\n".len();
    let client = client(&herdr).with_max_reply_bytes(expected_len as u64);

    assert_eq!(call(&client).await.unwrap(), json!("polly"));
}
