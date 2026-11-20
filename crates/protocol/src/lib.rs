#![forbid(unsafe_code)]

//! Language-neutral validated protocol types.
//!
//! ID kinds cannot be interchanged, including through the typed generator extension:
//! ```compile_fail
//! use openchums_protocol::{ChumId, TaskId};
//! fn own_task(_: TaskId) {}
//! own_task(ChumId::new("chum_abc123").unwrap());
//! ```

mod bridge;
pub use bridge::*;
mod client_api;
mod entities;
mod errors;
mod events;
mod ids;
mod manifest;
pub mod manifest_validation;
mod ports;
mod result;
mod time;
mod validation;

pub use client_api::*;
pub use entities::*;
pub use errors::*;
pub use events::*;
pub use ids::*;
pub use manifest::*;
pub use ports::*;
pub use result::*;
pub use time::*;
pub use validation::PrimitiveError;

#[cfg(test)]
mod primitives_tests;

mod engine;
pub use engine::*;
