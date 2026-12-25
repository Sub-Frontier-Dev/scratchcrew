//! The planning: the steps in which a planner writes a plan (`plan_make`), revises it after a
//! review (`plan_revise`) and fixes it after a run (`plan_fixes`), and the proof of the facts that
//! a plan names (`plan_facts`). This crate owns the order of these steps and their rounds.
//!
//! It starts planners through the worker crate and judges what they write with the plan crate. It
//! reads the settings for the rounds and the reviewers. The commands `scratchcrew plan make`,
//! `plan revise` and `plan fixes` use it.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod plan_facts;
pub mod plan_fixes;
pub mod plan_make;
pub mod plan_revise;
