//! The rmcp server (mcp.md sections 1, 7 and 8): capabilities, the 12 tools, the project-context
//! resource, and the per-call flow around a [`Backend`].
//!
//! Per tool call: parse the arguments (a mismatch is a JSON-RPC error); open the project and
//! read its state (`E_NO_PROJECT`, `E_INVALID_DATA`); check the parameters (`E_ARG`); run the
//! operation (the engine refreshes first, and refuses writes in an untrusted project); render
//! the body with `matyan_engine::compact`; collect the notices; answer with one text block.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};

use matyan_engine::Error;
use matyan_engine::compact::View;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeRequestParams, InitializeResult, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, ServerInitializeError};
use rmcp::transport::IntoTransport;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::backend::{Backend, ContextResource};
use crate::format::{self, Reply};
use crate::notices::NoticeQueue;
use crate::params::*;
use crate::tools::{INSTRUCTIONS, ToolName, definitions};

/// The URI of the project-context resource.
pub const CONTEXT_URI: &str = "matyan://context";
/// Its name.
pub const CONTEXT_NAME: &str = "project-context";
/// The oldest protocol revision the server supports (mcp.md section 1).
pub const MIN_PROTOCOL: &str = "2025-06-18";

/// How the server describes itself.
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// The server version in `serverInfo`.
    pub version: String,
}

impl Default for ServerOptions {
    fn default() -> Self {
        ServerOptions {
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

/// The MCP server: one per agent session and project.
pub struct MatyanServer<B: Backend> {
    inner: Mutex<Inner<B>>,
    tools: Vec<Tool>,
    version: String,
}

struct Inner<B> {
    backend: B,
    /// `clientInfo.name` from `initialize`.
    client_name: Option<String>,
    notices: NoticeQueue,
    /// Counts internal errors, for the log reference.
    internal_errors: u32,
}

/// One parsed tool call.
enum Call {
    Next(NextParams),
    Get(GetParams),
    Search(SearchParams),
    Claim(ClaimParams),
    Release(ReleaseParams),
    Create(CreateParams),
    Update(UpdateParams),
    Comment(CommentParams),
    Handoff(HandoffParams),
    Resume(ResumeParams),
    AskHuman(AskParams),
    Sync(SyncParams),
}

fn args<T: DeserializeOwned>(v: Value) -> Result<T, serde_json::Error> {
    // Missing arguments are an empty object.
    let v = if v.is_null() {
        Value::Object(Default::default())
    } else {
        v
    };
    serde_json::from_value(v)
}

impl Call {
    fn parse(tool: ToolName, v: Value) -> Result<Call, serde_json::Error> {
        Ok(match tool {
            ToolName::Next => Call::Next(args(v)?),
            ToolName::Get => Call::Get(args(v)?),
            ToolName::Search => Call::Search(args(v)?),
            ToolName::Claim => Call::Claim(args(v)?),
            ToolName::Release => Call::Release(args(v)?),
            ToolName::Create => Call::Create(args(v)?),
            ToolName::Update => Call::Update(args(v)?),
            ToolName::Comment => Call::Comment(args(v)?),
            ToolName::Handoff => Call::Handoff(args(v)?),
            ToolName::Resume => Call::Resume(args(v)?),
            ToolName::AskHuman => Call::AskHuman(args(v)?),
            ToolName::Sync => Call::Sync(args(v)?),
        })
    }

    fn validate(&self) -> Result<(), Error> {
        match self {
            Call::Next(p) => validate::next(p),
            Call::Get(p) => validate::get(p),
            Call::Search(p) => validate::search(p),
            Call::Claim(p) => validate::claim(p),
            Call::Release(p) => validate::release(p),
            Call::Create(p) => validate::create(p),
            Call::Update(p) => validate::update(p),
            Call::Comment(p) => validate::comment(p),
            Call::Handoff(p) => validate::handoff(p),
            Call::Resume(p) => validate::resume(p),
            Call::AskHuman(p) => validate::ask_human(p),
            Call::Sync(p) => validate::sync(p),
        }
    }

    /// Whether the call may sync: `sync`, and `claim` or `next` with `claim` (which sync
    /// first when `sync_before_claim` is on, mcp.md section 3.5).
    fn may_sync(&self) -> bool {
        match self {
            Call::Sync(_) | Call::Claim(_) => true,
            Call::Next(p) => p.claim(),
            _ => false,
        }
    }

    /// `detail: "full"`.
    fn full(&self) -> bool {
        match self {
            Call::Next(p) => p.detail().is_full(),
            Call::Get(p) => p.detail().is_full(),
            Call::Search(p) => p.detail().is_full(),
            Call::Resume(p) => p.detail().is_full(),
            _ => false,
        }
    }
}

impl<B: Backend> Inner<B> {
    /// Runs one call to its response text and whether it is an error. A panic anywhere in the
    /// call, not only in the operation, is answered as `E_INTERNAL`: rmcp runs each request in
    /// a task of its own, and a task that unwinds leaves its request without a response, so the
    /// client would wait for it forever.
    fn call(&mut self, call: Call, client_name: Option<String>) -> (String, bool) {
        match catch_unwind(AssertUnwindSafe(|| self.respond(call, client_name))) {
            Ok(r) => r,
            Err(panic) => {
                let e = self.internal(panic.as_ref());
                // Nothing here reads the backend, which may be what panicked.
                let view = View::new(String::new(), matyan_engine::clock::system_now_ms());
                let (body, _) = format::error(&view, &e);
                (format::response(&self.notices.take(), &body), true)
            }
        }
    }

    /// Logs a panic to stderr and returns its `E_INTERNAL` error. The backend is reset: the
    /// panic may have stopped it half-way through an operation.
    fn internal(&mut self, panic: &(dyn std::any::Any + Send)) -> Error {
        self.internal_errors += 1;
        let reference = format!("mcp-{}", self.internal_errors);
        let what = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("panic");
        eprintln!("matyan mcp: internal error {reference}: {what}");
        self.backend.reset_after_panic();
        Error::internal(format!(
            "internal error (log reference {reference}; see the server's stderr)"
        ))
    }

    fn respond(&mut self, call: Call, client_name: Option<String>) -> (String, bool) {
        let client = self.client_name.clone().or(client_name);
        self.backend.start(client.as_deref());
        let full = call.full();
        let syncs = call.may_sync();
        // "Now" is read before the operation, as the CLI twins do, so a fresh claim shows its
        // whole lease.
        let now = self.backend.now_ms();
        let result = match catch_unwind(AssertUnwindSafe(|| self.run(call))) {
            Ok(r) => r,
            Err(panic) => Err(self.internal(panic.as_ref())),
        };
        // A sync (also the one of `sync_before_claim`) may start or end a state notice:
        // `sync_refused` after a refused fetch, `sync_stale` cleared by a fetch.
        if syncs && let Ok(s) = self.backend.status() {
            self.notices.state(&s);
        }
        let me = self.backend.actor_id().unwrap_or_default();
        let view = View::new(me, now).full(full);
        let (body, shown, is_error) = match &result {
            Ok(reply) => {
                let (b, s) = format::body(&view, reply);
                (b, s, false)
            }
            Err(e) => {
                let (b, s) = format::error(&view, e);
                (b, s, true)
            }
        };
        for n in self.backend.notices(&shown) {
            self.notices.push(n);
        }
        let notices = self.notices.take();
        (format::response(&notices, &body), is_error)
    }

    fn run(&mut self, call: Call) -> Result<Reply, Error> {
        let status = self.backend.status()?;
        self.notices.state(&status);
        call.validate()?;
        let b = &mut self.backend;
        Ok(match call {
            Call::Next(p) => Reply::Next(b.next(&p)?),
            Call::Get(p) => Reply::Get(b.get(&p)?),
            Call::Search(p) => {
                let r = b.search(&p)?;
                Reply::Search(r, p.query.clone(), p.offset())
            }
            Call::Claim(p) => Reply::Claim(b.claim(&p)?),
            Call::Release(p) => Reply::Release(b.release(&p)?),
            Call::Create(p) => Reply::Create(b.create(&p)?),
            Call::Update(p) => Reply::Update(b.update(&p)?),
            Call::Comment(p) => {
                let r = b.comment(&p)?;
                Reply::Comment(r, p.kind().to_string())
            }
            Call::Handoff(p) => Reply::Handoff(b.handoff(&p)?),
            Call::Resume(p) => Reply::Resume(b.resume(&p)?),
            Call::AskHuman(p) => Reply::AskHuman(b.ask_human(&p)?),
            Call::Sync(p) => Reply::Sync(b.sync(&p)?),
        })
    }
}

impl<B: Backend> MatyanServer<B> {
    pub fn new(backend: B, options: ServerOptions) -> MatyanServer<B> {
        MatyanServer {
            inner: Mutex::new(Inner {
                backend,
                client_name: None,
                notices: NoticeQueue::new(),
                internal_errors: 0,
            }),
            tools: definitions(),
            version: options.version,
        }
    }

    /// The server's capabilities, info and instructions (mcp.md section 1).
    pub fn config(&self) -> ServerConfig {
        let mut caps = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        if let Some(t) = caps.tools.as_mut() {
            t.list_changed = Some(false);
        }
        ServerConfig::new(caps)
            .with_server_info(Implementation::new("matyan", self.version.clone()))
            .with_instructions(INSTRUCTIONS)
    }

    /// Runs one tool call to its response text and whether it is an error. A JSON-RPC error
    /// (unknown tool, arguments that don't match the schema) is `Err`.
    pub async fn call(
        &self,
        name: &str,
        arguments: Value,
        client_name: Option<String>,
    ) -> Result<(String, bool), McpError> {
        let tool = ToolName::parse(name)
            .ok_or_else(|| McpError::invalid_params(format!("unknown tool {name:?}"), None))?;
        let call = Call::parse(tool, arguments).map_err(|e| {
            McpError::invalid_params(format!("invalid arguments for {name}: {e}"), None)
        })?;
        let mut inner = self.inner.lock().await;
        Ok(inner.call(call, client_name))
    }

    async fn context(&self, client_name: Option<String>) -> Result<ContextResource, Error> {
        let mut inner = self.inner.lock().await;
        let client = inner.client_name.clone().or(client_name);
        inner.backend.start(client.as_deref());
        inner.backend.context()
    }
}

fn tool_result(text: String, is_error: bool) -> CallToolResult {
    let mut result = CallToolResult::default();
    result.content = vec![ContentBlock::text(text)];
    if is_error {
        result.is_error = Some(true);
    }
    result
}

impl<B: Backend> ServerHandler for MatyanServer<B> {
    fn get_info(&self) -> ServerConfig {
        self.config()
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        let all = ProtocolVersion::KNOWN_VERSIONS;
        let first = all
            .iter()
            .position(|v| v.as_str() >= MIN_PROTOCOL)
            .unwrap_or(all.len());
        Cow::Borrowed(&all[first..])
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        context.peer.set_peer_info(request.clone());
        {
            let mut inner = self.inner.lock().await;
            if inner.client_name.is_none() {
                inner.client_name = Some(request.client_info.name.clone());
            }
        }
        self.negotiate_initialize(&request)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.tools.clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let arguments = request.arguments.map_or(Value::Null, Value::Object);
        let client = context.client_info().map(|c| c.name);
        let (text, is_error) = self.call(&request.name, arguments, client).await?;
        Ok(tool_result(text, is_error).into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let client = context.client_info().map(|c| c.name);
        let resources = match self.context(client).await {
            Ok(ContextResource::Available(text)) => vec![
                Resource::new(CONTEXT_URI, CONTEXT_NAME)
                    .with_mime_type("text/markdown")
                    .with_size(text.len() as u64),
            ],
            _ => Vec::new(),
        };
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if request.uri != CONTEXT_URI {
            return Err(McpError::resource_not_found(
                format!("no resource {}; the only one is {CONTEXT_URI}", request.uri),
                None,
            ));
        }
        let client = context.client_info().map(|c| c.name);
        let why = match self.context(client).await {
            Ok(ContextResource::Available(text)) => {
                let contents =
                    ResourceContents::text(text, CONTEXT_URI).with_mime_type("text/markdown");
                return Ok(ReadResourceResult::new(vec![contents]).into());
            }
            Ok(ContextResource::Untrusted) => "the project is not trusted on this machine, so its \
                context is withheld; ask the human to run \"matyan trust\""
                .to_string(),
            Ok(ContextResource::None) => "the project has no context".to_string(),
            Err(e) => format!(
                "the context is not available: {}: {}",
                e.code_str(),
                e.message
            ),
        };
        Err(McpError::resource_not_found(why, None))
    }
}

/// Serves `backend` over `transport` until the client closes it. Claims are not released at the
/// end (mcp.md section 1).
pub async fn serve<B, T, E, A>(
    backend: B,
    options: ServerOptions,
    transport: T,
) -> std::io::Result<()>
where
    B: Backend,
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let server = MatyanServer::new(backend, options);
    let running = match server.serve(transport).await {
        Ok(r) => r,
        // The client went away before initializing: nothing to do.
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(e) => return Err(std::io::Error::other(e)),
    };
    running.waiting().await.map_err(std::io::Error::other)?;
    Ok(())
}

/// Serves `backend` over stdin and stdout. Stdout carries protocol messages only; logs go to
/// stderr.
pub async fn serve_stdio<B: Backend>(backend: B, options: ServerOptions) -> std::io::Result<()> {
    serve(backend, options, rmcp::transport::stdio()).await
}

/// [`serve_stdio`] on a runtime of its own, for callers without one (the `matyan mcp`
/// command). Returns when stdin closes.
pub fn run_stdio<B: Backend>(backend: B, options: ServerOptions) -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = rt.block_on(serve_stdio(backend, options));
    // A pending read on stdin can't be cancelled; don't wait for it.
    rt.shutdown_background();
    result
}
