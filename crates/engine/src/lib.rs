#![forbid(unsafe_code)]
//! Validated engine adapter boundary, offline scripted engine, shared conformance checks and MCP invoker.
mod bridge;
mod contract;
mod fake;
mod mcp_invoker;
pub use bridge::*;
pub use contract::*;
pub use fake::*;
pub use mcp_invoker::*;
// The turn runner lives in `core` so runtime services can drive engine sessions over the port alone
// (S-062a); it is re-exported here for existing callers.
pub use openchums_core::{
    ApprovalAnswer, ApprovalHandler, EventHandler, ToolActivity, TurnHandlers, TurnResult, TurnUsage,
    contract_error, run_turn, run_turn_with_handlers, validated_event,
};
