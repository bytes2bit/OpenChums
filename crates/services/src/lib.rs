#![forbid(unsafe_code)]

//! Runtime services (SPEC §4.2) that turn triggers into tasks and run them, as plain code over the
//! `core` ports (INV-15). The event router lands with S-056; the scheduler, session manager and
//! coordinator follow in S-061 to S-063.

mod event_router;

pub use event_router::*;
