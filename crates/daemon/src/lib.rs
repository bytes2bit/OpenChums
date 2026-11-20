#![forbid(unsafe_code)]

//! The OpenChums daemon (SPEC §4.1, §4.2): the composition root as a library, so a client such as a
//! Tauri app can embed or launch it, and the thin `openchumsd` binary.

mod config;
mod ids;
mod logging;
mod notifications;
mod publish;
mod runtime;
mod skill_drafts;
mod skill_lifecycle;

pub use config::*;
pub use ids::*;
pub use logging::*;
pub use publish::*;
pub use runtime::*;
