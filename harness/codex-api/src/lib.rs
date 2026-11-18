#![forbid(unsafe_code)]
//! Reduced subscription transport primitives from the pinned OpenAI Codex tree.

/// The Codex release line the pinned extraction belongs to, sent as `client_version` on catalog
/// reads. Upstream release builds send their release version; a source build sends `0.0.0`, which
/// the catalog may not serve current models to (ADR-0044). Update it with the pin.
pub const CLIENT_VERSION: &str = "0.170.0";
pub mod login;
pub mod models;
mod quota;
mod rate_limits;
pub mod responses;
pub mod responses_client;

pub use quota::*;
pub use rate_limits::*;
