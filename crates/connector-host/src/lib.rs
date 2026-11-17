#![forbid(unsafe_code)]

//! Connector host (SPEC §11): validates connector packages and manifests, installs packages into the
//! home, and applies the install lifecycle (§11.6, ADR-0017). Process supervision, MCP clients, event
//! ingestion and trust checks arrive with S-055 to S-057.

mod config;
mod errors;
mod host;
mod manifest;
mod package;

pub use config::*;
pub use errors::*;
pub use host::*;
pub use manifest::*;
pub use package::*;
