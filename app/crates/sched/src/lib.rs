//! The scheduler: a proxy in front of the model servers that decides what to load.
//! It can run on its own machine. See `docs/scheduler.md`.
//!
//! This crate owns the choice of the model that a GPU holds (`brain`), the settings file of the
//! scheduler (`config`) and its server (`serve`). It reads its own settings file and none of
//! scratchcrew, and it uses the base alone. Its one user is the command `scratchcrew sched`.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod brain;
pub mod config;
pub mod serve;
