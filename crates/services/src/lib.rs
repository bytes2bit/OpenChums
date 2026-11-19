#![forbid(unsafe_code)]

//! Runtime services (SPEC §4.2) that turn triggers into tasks and run them, as plain code over the
//! `core` ports (INV-15). The event router (S-056) and the scheduler (S-061) create tasks, the session
//! manager (S-062) runs sessions and the coordinator (S-063) runs tasks in them, the worker gate (S-100a) answers worker runs the skill runner (S-100) runs pinned skills and the task starter (S-102) queues attended skill tasks.

mod conversation;
mod coordinator;
mod event_router;
mod housekeeping;
mod scheduler;
mod sessions;
mod skill_runner;
mod task_start;
mod workers;

pub use conversation::*;
pub use coordinator::*;
pub use event_router::*;
pub use housekeeping::*;
pub use scheduler::*;
pub use sessions::*;
pub use skill_runner::*;
pub use task_start::*;
pub use workers::*;
