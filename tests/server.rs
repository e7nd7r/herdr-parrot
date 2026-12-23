//! Drives the server through a real MCP client over an in-memory duplex pipe.

use std::time::Duration;

use herdr_parrot::Parrot;
use rmcp::{ServiceExt, model::CallToolRequestParams};

#[tokio::test]
async fn lists_and_calls_echo_tool() -> anyhow::Result<()> {
    let (server_io, client_io) = tokio::io::duplex(4096);
    let server = tokio::spawn(async move {
        let running = Parrot.serve(server_io).await?;
        running.waiting().await?;
        anyhow::Ok(())
    });

    let client = ().serve(client_io).await?;

    let info = client.peer_info().expect("server sent initialize result");
    let name = info.server_info.as_ref().map(|i| i.name.as_str());
    assert_eq!(name, Some(env!("CARGO_PKG_NAME")));

    let tools = client.list_all_tools().await?;
    assert!(tools.iter().any(|t| t.name == "echo"));

    let args = serde_json::json!({ "text": "polly" });
    let result = client
        .call_tool(
            CallToolRequestParams::new("echo").with_arguments(args.as_object().unwrap().clone()),
        )
        .await?;
    let text = result.content[0].as_text().map(|t| t.text.as_str());
    assert_eq!(text, Some("polly"));

    // Closing the client must let the server finish on its own and cleanly;
    // aborting the task would hide a server-side error or a hang.
    client.cancel().await?;
    let finished = tokio::time::timeout(Duration::from_secs(1), server).await;
    assert!(
        matches!(finished, Ok(Ok(Ok(())))),
        "server did not shut down cleanly: {finished:?}"
    );
    Ok(())
}
