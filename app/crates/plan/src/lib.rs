//! The format of a plan and of a report, and the check of a plan. This crate owns what a plan
//! file holds: its tasks and their fields (`plan`), the skeleton and the size of a plan
//! (`skeleton`), the design section, the lines that the harness keeps below a plan (`plan_marks`),
//! the labeled lines and the status of a report (`label`, `report`), the check that finds the
//! errors of a plan (`plan_check`) and the rounds that send them back to a planner (`plan_fix`).
//!
//! It reads text and decides. It reads no settings and starts no worker: the planning, the worker
//! and the run loop above it do that with what this crate finds.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod design;
pub mod label;
pub mod plan;
pub mod plan_check;
pub mod plan_fix;
pub mod plan_marks;
pub mod report;
pub mod skeleton;
