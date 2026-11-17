#![forbid(unsafe_code)]

//! Runtime services (SPEC §4.2) that turn triggers into tasks and run them, as plain code over the
//! `core` ports (INV-15). The event router (S-056) and the scheduler (S-061) create tasks; the session
//! manager and coordinator follow in S-062 and S-063.

mod event_router;
mod scheduler;

pub use event_router::*;
pub use scheduler::*;
