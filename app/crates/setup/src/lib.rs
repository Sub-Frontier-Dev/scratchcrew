//! The one place that joins the code index with the crates above it, which the index must not
//! know: the providers of the languages and the docs. Each command that needs the index of the
//! user builds it here.
//!
//! This crate owns no rule of its own. It is the home of each join of crates that must not know
//! each other. Its users are the commands and the parts that need the whole index: the MCP
//! server, the start of a worker, the run loop and the control commands.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

use std::sync::Arc;

use anyhow::Result;
use scratchcrew_config::config::Config;

use scratchcrew_index::index::Indexer;

/// The index of the settings, with the providers that come with scratchcrew, those of the user,
/// and the docs as its store of documentation.
pub fn index(config: &Config) -> Result<Indexer> {
    Indexer::of(config, scratchcrew_providers::of_user()?, Some(Arc::new(scratchcrew_docs::ForIndex)))
}
