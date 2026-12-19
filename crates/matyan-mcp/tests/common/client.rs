//! An in-process MCP client: newline-delimited JSON-RPC over a tokio duplex pipe to a server
//! running in the same test.

#![allow(dead_code)]

use matyan_mcp::{Backend, ServerOptions};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
use tokio::task::JoinHandle;

pub struct Client {
    writer: WriteHalf<DuplexStream>,
    reader: BufReader<ReadHalf<DuplexStream>>,
    next_id: u64,
    server: Option<JoinHandle<std::io::Result<()>>>,
}

impl Client {
    /// Starts a server for `backend` and connects to it (not initialized yet).
    pub fn start<B: Backend>(backend: B, options: ServerOptions) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(matyan_mcp::serve(backend, options, theirs));
        let (read, write) = tokio::io::split(ours);
        Client {
            writer: write,
            reader: BufReader::new(read),
            next_id: 1,
            server: Some(server),
        }
    }

    /// Writes one raw line.
    pub async fn send_raw(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
        self.writer.flush().await.unwrap();
    }

    pub async fn send(&mut self, message: &Value) {
        self.send_raw(&serde_json::to_string(message).unwrap())
            .await;
    }

    /// Reads one message.
    pub async fn recv(&mut self) -> Value {
        let mut line = String::new();
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.reader.read_line(&mut line),
        )
        .await
        .expect("a response within 10 s")
        .unwrap();
        assert!(n > 0, "the server closed the connection");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    /// Sends a request and returns the whole response message.
    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let msg = self.recv().await;
            if msg.get("id") == Some(&json!(id)) {
                return msg;
            }
        }
    }

    pub async fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
            .await;
    }

    /// `initialize` as `client_name` at protocol 2025-06-18, then `notifications/initialized`.
    pub async fn initialize(&mut self, client_name: &str) -> Value {
        let r = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": client_name, "version": "1.0.0"}
                }),
            )
            .await;
        self.notify("notifications/initialized").await;
        r
    }

    /// Calls a tool and returns its text and `isError`.
    pub async fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let r = self
            .request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await;
        let result = r
            .get("result")
            .unwrap_or_else(|| panic!("{tool}: no result: {r}"));
        let content = result["content"].as_array().expect("content");
        assert_eq!(content.len(), 1, "one content block: {result}");
        assert_eq!(content[0]["type"], "text");
        assert!(result.get("structuredContent").is_none());
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (content[0]["text"].as_str().unwrap().to_string(), is_error)
    }

    /// Closes the client's side and waits for the server to exit.
    pub async fn close(mut self) -> std::io::Result<()> {
        self.writer.shutdown().await.unwrap();
        drop(self.writer);
        let server = self.server.take().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), server)
            .await
            .expect("the server exits when its input closes")
            .unwrap()
    }
}
