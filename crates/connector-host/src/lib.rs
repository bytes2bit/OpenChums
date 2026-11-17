#![forbid(unsafe_code)]

//! Connector host (SPEC §11): validates connector packages and manifests, installs packages into the
//! home, applies the install lifecycle (§11.6, ADR-0017), and runs connectors as standard MCP servers
//! under supervision (§11.4, ADR-0018). Event sources emit to a loopback endpoint or are polled, and
//! their events feed the trigger pipeline (§11.2, ADR-0019). Trust checks arrive with S-057.

mod config;
mod errors;
mod events;
mod host;
mod launch;
mod manifest;
mod mcp;
mod package;
mod runtime;

pub use config::*;
pub use errors::*;
pub use events::*;
pub use host::*;
pub use launch::*;
pub use manifest::*;
pub use mcp::*;
pub use package::*;
pub use runtime::*;
