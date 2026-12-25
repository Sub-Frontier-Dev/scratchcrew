//! The one place that joins the code index with the crates above it, which the index must not
//! know: the providers of the languages and the docs. Each command that needs the index of the
//! user builds it here.

use std::sync::Arc;

use anyhow::Result;
use scratchcrew_config::config::Config;

use scratchcrew_index::index::Indexer;

/// The index of the settings, with the providers that come with scratchcrew, those of the user,
/// and the docs as its store of documentation.
pub fn index(config: &Config) -> Result<Indexer> {
    Indexer::of(config, scratchcrew_providers::of_user()?, Some(Arc::new(scratchcrew_docs::ForIndex)))
}
