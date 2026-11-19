#![forbid(unsafe_code)]

//! Pure domain logic and port traits; no I/O or ambient time.

mod task;
pub use task::*;

mod cron;
pub use cron::*;

mod trigger;
pub use trigger::*;

mod events;
pub use events::*;

mod schedule;
pub use schedule::*;

mod turn;
pub use turn::*;

mod session;
pub use session::*;

mod coordinator;
pub use coordinator::*;

mod conversation;
pub use conversation::*;

mod briefing;
pub use briefing::*;

mod housekeeping;
pub use housekeeping::*;

mod canonical;
pub use canonical::*;
mod action;
pub use action::*;
mod lease;
pub use lease::*;
mod connector;
pub use connector::*;

pub(crate) fn enum_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .expect("enum")
        .as_str()
        .expect("string enum")
        .to_owned()
}

mod ports;
pub use ports::*;

mod policy;
pub use policy::*;

mod grant;
pub use grant::*;

mod memory;
pub use memory::*;

mod skill;
pub use skill::*;

mod worker_policy;
pub use worker_policy::*;

mod skill_run;
pub use skill_run::*;
mod attended;
pub use attended::*;

mod tools;
pub use tools::*;

mod context;
pub use context::*;

mod status;
pub use status::*;

mod budget;
pub use budget::*;

mod routing;
pub use routing::*;

mod cache_plan;
pub use cache_plan::*;

#[cfg(test)]
mod domain_test_helpers;
