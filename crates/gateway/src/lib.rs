#![forbid(unsafe_code)]
//! Session-scoped standard MCP gateway and runtime-enforced action pipeline.
mod server;
pub use server::*;
mod pipeline;
pub use pipeline::*;
mod runtime_tools;
pub use runtime_tools::*;
mod taint;
pub use taint::*;
