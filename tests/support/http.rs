//! A bare HTTP/1.1 client: the tests need full control over `Host`,
//! `Authorization` and `Origin`, which HTTP libraries fill in or normalize.

use std::{fmt::Write as _, io, net::SocketAddr};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// A parsed response.
#[derive(Debug)]
pub struct Response {
    /// Status code.
    pub status: u16,
    /// Header names in lower case, with their values.
    pub headers: Vec<(String, String)>,
    /// The body as text.
    pub body: String,
}

impl Response {
    /// The value of the header `name`, given in lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The text a tool call answered with.
    pub fn tool_text(&self) -> String {
        let body: Value =
            serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {self:?}"));
        body["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{body}"))
            .to_owned()
    }
}

/// Sends one request with exactly `headers` besides the framing ones.
pub async fn send(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> io::Result<Response> {
    let mut message = format!("{method} {target} HTTP/1.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        write!(message, "{name}: {value}\r\n").unwrap();
    }
    write!(message, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();

    let mut stream = TcpStream::connect(addr).await?;
    // One write: the server may refuse on the headers alone and close, and a
    // body arriving after that would reset the connection and lose the answer.
    stream.write_all(message.as_bytes()).await?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await?;

    let (head, body) = raw
        .split_once("\r\n\r\n")
        .ok_or(io::ErrorKind::UnexpectedEof)?;
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok());
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    Ok(Response {
        status: status.ok_or(io::ErrorKind::InvalidData)?,
        headers,
        body: body.to_owned(),
    })
}

/// Posts a JSON-RPC message to `/mcp` with `headers` added.
pub async fn post_mcp(
    addr: SocketAddr,
    headers: &[(&str, &str)],
    message: &Value,
) -> io::Result<Response> {
    let mut all = vec![
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];
    all.extend_from_slice(headers);
    send(addr, "POST", "/mcp", &all, &message.to_string()).await
}

/// The JSON-RPC message that calls `tool` without arguments.
pub fn tool_call(tool: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": {} },
    })
}

/// The JSON-RPC message a client opens with.
pub fn initialize() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "0" },
        },
    })
}
