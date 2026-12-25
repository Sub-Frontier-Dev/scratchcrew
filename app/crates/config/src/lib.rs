//! The settings of scratchcrew. This crate owns the types of `scratchcrew.toml` and their defaults
//! (`config`), the roles and the model of each (`roles`), the settings of the hooks of the user
//! (`user_hooks`) and what a role tells the scheduler of the models (`schedule`). A setting is a
//! typed field with a default.
//!
//! Each crate that reads a setting depends on this one. It knows the base and two constants of the
//! plan format, and nothing of the web tools, the sandbox, the index or a worker. A type that is
//! the form of a setting lives here also when one other crate alone reads it, such as
//! `RoleSandbox` for the sandbox.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod config;
pub mod roles;
pub mod schedule;
pub mod user_hooks;
