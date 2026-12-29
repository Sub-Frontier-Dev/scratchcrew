//! Which projects the graph program has. It gives the names of all of them in pages, and a computer with many
//! repositories waits for seconds on each page. This module owns the rule how a build asks for less.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::OnceCell;

use super::Indexer;

/// From so many projects on, the names of all of them come sooner than an answer for each.
const FEW: usize = 20;

/// What one build of an index knows about the projects of the graph program.
#[derive(Default)]
pub(super) struct Known {
    /// Those of the list that a work tree takes over.
    lent: HashSet<String>,
    asked: AtomicUsize,
    all: OnceCell<HashSet<String>>,
}

#[derive(Deserialize)]
struct Status {
    status: String,
}

impl Known {
    pub(super) fn with(lent: HashSet<String>) -> Known {
        Known { lent, ..Known::default() }
    }

    /// True if the graph program has the project `name`. A name that is not in the names of all can have come later.
    pub(super) async fn has(&self, indexer: &Indexer, name: &str) -> Result<bool> {
        if self.lent.contains(name) || self.all.get().is_some_and(|all| all.contains(name)) {
            return Ok(true);
        }
        let is_one_of_few = self.asked.fetch_add(1, Ordering::Relaxed) < FEW;
        if (is_one_of_few || self.all.initialized()) && indexer.is_ready(name).await {
            return Ok(true);
        }
        Ok(self.all.get_or_try_init(|| indexer.projects()).await?.contains(name))
    }
}

impl Indexer {
    /// False also if the graph program does not say it, so a caller asks for the names of all then.
    async fn is_ready(&self, name: &str) -> bool {
        match self.graph("index_status", json!({"project": name})).await {
            Ok(answer) => Status::deserialize(answer).is_ok_and(|about| about.status == "ready"),
            Err(error) => {
                tracing::debug!("no status of {name}: {error:#}");
                false
            }
        }
    }
}
