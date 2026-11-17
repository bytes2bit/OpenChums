#![forbid(unsafe_code)]

//! Pure domain logic and port traits; no I/O or ambient time.

mod task;
pub use task::*;
