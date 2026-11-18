#![forbid(unsafe_code)]

//! Runtime services (SPEC §4.2) that turn triggers into tasks and run them, as plain code over the
//! `core` ports (INV-15). The event router (S-056) and the scheduler (S-061) create tasks, the session
//! manager (S-062) runs sessions and the coordinator (S-063) runs tasks in them.

mod conversation;
mod coordinator;
mod event_router;
mod scheduler;
mod sessions;

pub use conversation::*;
pub use coordinator::*;
pub use event_router::*;
pub use scheduler::*;
pub use sessions::*;
