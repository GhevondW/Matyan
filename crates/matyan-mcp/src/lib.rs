//! The stdio MCP server for agents (`matyan mcp`).
//!
//! Spec: `docs/spec/mcp.md`. The server is the protocol, the tool definitions, the argument
//! checks and the notice queue; [`EngineBackend`] runs the operations on `matyan-engine`, and
//! every line of text comes from `matyan_engine::compact`, the formatter the CLI's `--compact`
//! uses too, so a tool and its CLI twin answer byte for byte the same (cli.md section 7).
//!
//! - [`params`] has the 12 tools' parameters and their argument checks.
//! - [`tools`] has tool definitions and the `instructions` string.
//! - [`backend`] has the [`Backend`] trait and the data around it.
//! - [`engine_backend`] has [`EngineBackend`], the backend on the engine.
//! - [`format`] has bodies (through `compact`), state notices, `sync`, the layout.
//! - [`notices`] has the per-response notice queue.
//! - [`server`] has the rmcp server, [`serve_stdio`] and [`run_stdio`].

pub mod backend;
pub mod engine_backend;
pub mod format;
pub mod notices;
pub mod params;
pub mod server;
pub mod tools;

pub use backend::Backend;
pub use engine_backend::EngineBackend;
pub use server::{MatyanServer, ServerOptions, run_stdio, serve, serve_stdio};
