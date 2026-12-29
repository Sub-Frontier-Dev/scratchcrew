//! What a command of a worker may reach. This crate owns the view of the sandbox, which says
//! which folders a command sees, reads and writes (`sandbox`), the paths that a task names (`named`), the runner that starts a command in
//! that view (`sandbox_run`), the room of a worker with its own /tmp and its caches (`room`,
//! `own_cache`, `tree_folders`, `nuget`, `rubygems`, `luarocks`), the network of a command (`sandbox_net`), the container service of a worker
//! (`sandbox_containers`), the fence that judges the paths of a file tool (`fence`), and the
//! layout of the cache folder that the view shows parts of (`cache_layout`).
//!
//! A check here fails closed: a value that is missing or cannot be read hides more, never less.
//!
//! It uses the base and one type of the settings, `RoleSandbox`, which is the sandbox table of one
//! role as a command gets it. That type is its only use of the settings. It knows nothing of the
//! code index: the code that builds the inputs of a view gives the function that knows the copies
//! of libraries (`sandbox::Copies`). The index, the worker and the run loop use this crate.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

pub mod cache_layout;
pub mod fence;
mod luarocks;
pub mod named;
pub mod nuget;
pub mod own_cache;
mod python;
pub mod room;
mod rubygems;
pub mod sandbox;
pub mod sandbox_containers;
pub mod sandbox_net;
pub mod sandbox_run;
mod tree_folders;
