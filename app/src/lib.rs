//! scratchcrew: the harness of coding agents. It offers web tools and a code index over MCP, decides the
//! sandbox of the workers, checks and makes plans, runs them, and chooses the models.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

pub mod ctl;
pub mod dash;
pub mod doctor;

pub mod run;
pub mod skill_eval;
