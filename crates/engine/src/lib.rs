#![forbid(unsafe_code)]
//! Validated engine adapter boundary, offline scripted engine, shared conformance checks and MCP invoker.
mod contract;
mod fake;
mod mcp_invoker;
mod turn;
pub use contract::*;
pub use fake::*;
pub use mcp_invoker::*;
pub use turn::*;
