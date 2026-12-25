//! The worker: one agent that does one task. This crate owns the start of a worker
//! (`delegate`), what the worker gets from the harness (`harness`, with the config of crewhand in
//! `crewhand`), the questions of a worker to the planner (`ask`, `plan_change`), the review of a
//! task (`review_task`), what a worker leaves behind (`events`, `stages`, `workers`, `inspect`)
//! and the way its change comes back (`change`, `take`).
//!
//! `ask`, `delegate`, `harness` and `crewhand` use each other, because a worker can start a
//! planner, which is a worker. That cycle stays inside this crate.
//!
//! It uses the plan format, the settings, the web tools, the web cache, the sandbox and the code
//! index, and it builds the index of the settings through the crate `scratchcrew-setup`. The
//! planning, the run loop, the control commands and the command line use it.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod ask;
pub mod change;
pub mod crewhand;
pub mod delegate;
pub mod events;
pub mod harness;
pub mod inspect;
pub mod plan_change;
pub mod review_task;
pub mod stages;
pub mod take;
pub mod workers;
