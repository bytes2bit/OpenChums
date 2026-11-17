#![forbid(unsafe_code)]

//! Connector host (SPEC §11): validates connector packages and manifests, installs packages into the
//! home, applies the install lifecycle (§11.6, ADR-0017), and runs connectors as standard MCP servers
//! under supervision (§11.4, ADR-0018). Event ingestion and trust checks arrive with S-056 and S-057.

mod config;
mod errors;
mod host;
mod launch;
mod manifest;
mod mcp;
mod package;
mod runtime;

pub use config::*;
pub use errors::*;
pub use host::*;
pub use launch::*;
pub use manifest::*;
pub use mcp::*;
pub use package::*;
pub use runtime::*;
