#![forbid(unsafe_code)]
//! The Client API (SPEC §12, ADR-0027): JSON-RPC 2.0 over a WebSocket, paired-client tokens, and the
//! resumable per-Chum event stream. It reaches the rest of the runtime only through ports and the method
//! table the composition root fills in.
mod control;
mod conversation;
mod feed;
mod registry;
mod rpc;
mod server;
mod work;
pub use control::*;
pub use conversation::*;
pub use feed::*;
pub use registry::*;
pub use rpc::*;
pub use server::*;
pub use work::*;
