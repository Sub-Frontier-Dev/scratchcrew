//! The code index. This crate owns the graph of a repository and of its libraries, the copies of
//! libraries and sources in the cache, the contract of a provider (`index::provider`), and the
//! notes that lead a worker from a file tool to the index (`index::notes`, `lookups`, `web_note`).
//!
//! It knows no language and no documentation. A provider is a program that it starts, and a
//! provider that comes with scratchcrew reaches it as data (`index::provider::BuiltIn`). What it
//! may ask of a store of documentation is the trait `index::DocStore`. The crates above it give
//! both, and `setup::index` builds the `Indexer` of the settings with them.
//!
//! It uses the base, the settings, the web tools (for what is known of a closed way to the web)
//! and the sandbox (its providers run in the view of a worker). The providers, the docs, the MCP
//! server, the worker and the run loop use it.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

pub mod index;
pub mod lookups;
pub mod web_note;
