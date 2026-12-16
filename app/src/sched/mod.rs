//! The scheduler: a proxy in front of the model servers that decides what to load.
//! It can run on its own machine. See `docs/scheduler.md`.

pub mod brain;
pub mod config;
pub mod serve;
