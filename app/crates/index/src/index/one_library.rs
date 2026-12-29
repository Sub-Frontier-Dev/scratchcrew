//! The index of single libraries: their files come into a folder of the cache, and the graph program reads them there.
//! This module owns how many of them run at once.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;

use super::answer::Made;
use super::known::Known;
use super::provider::{self, Library};
use super::{AT_ONCE, Indexer, brought, cache, copy};

/// A library to index: its place in a list, and whether it is built again.
pub(super) struct Job {
    pub at: usize,
    pub library: Library,
    pub again: bool,
}

impl Indexer {
    /// Index these libraries in their order, several at once. `done` gets each result at once.
    pub(super) async fn index_each(
        self: &Arc<Self>,
        tree: &Path,
        jobs: Vec<Job>,
        known: Known,
        done: impl Fn(&Library, &Result<String>) -> Result<()>,
    ) -> Result<Vec<(usize, Result<String>)>> {
        let (known, reach) = (Arc::new(known), Arc::new(self.reach_for(tree).await?));
        let mut running = tokio::task::JoinSet::new();
        let mut results = Vec::new();
        let mut jobs = jobs.into_iter();
        loop {
            for Job { at, library, again } in jobs.by_ref().take(AT_ONCE - running.len()) {
                let (me, known, tree, reach) = (self.clone(), known.clone(), tree.to_path_buf(), reach.clone());
                running.spawn(async move {
                    let indexed = me.index_library(&tree, &library, &known, again, &reach).await;
                    (at, library, indexed)
                });
            }
            let Some(finished) = running.join_next().await else { break };
            let (at, library, indexed) = finished?;
            done(&library, &indexed)?;
            results.push((at, indexed));
        }
        results.sort_by_key(|(at, _)| *at);
        Ok(results)
    }

    pub(super) async fn index_library(&self, tree: &Path, library: &Library, known: &Known, again: bool, reach: &copy::Reach) -> Result<String> {
        let name = library.project();
        let layout = self.layout();
        let folder = layout.copy(cache::Copy::Library, &name);
        // Two workers can start at the same time.
        let lock = scratchcrew_base::flock::open(&layout.lock(cache::Copy::Library, &name))?;
        let lock = tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(lock)).await??;
        let done = layout.done(cache::Copy::Library, &name);
        let stamp = copy::stamp(library);
        let same = std::fs::read_to_string(&done).is_ok_and(|text| text == stamp);
        if !again && same && known.has(self, &name).await? {
            return Ok(name);
        }
        scratchcrew_base::shared_files::remove_mark(&done)?;
        let made = layout.made(&name);
        let mut from = library.clone();
        if let Some(key) = &library.fetch {
            #[expect(clippy::let_underscore_must_use, reason = "the folder is usually not there, and create_dir_all below fails if it cannot be used")]
            let _ = std::fs::remove_dir_all(&made);
            std::fs::create_dir_all(&made)?;
            let provider = library.provider.as_ref().with_context(|| format!("no provider reported {}", library.name))?;
            provider::fetch(provider, key, &made, &self.call(provider, tree, None).await).await?;
            from.source = Some(made.clone());
        }
        let target = folder.clone();
        // The sources that the provider fetched lie in the folder of the copies, which no worker sees.
        let reach = if library.fetch.is_some() { reach.with(&made) } else { reach.clone() };
        let files = tokio::task::spawn_blocking(move || copy::copy(&from, &target, &reach)).await??;
        #[expect(clippy::let_underscore_must_use, reason = "a fetched folder that stays is removed before the next fetch")]
        let _ = std::fs::remove_dir_all(&made);
        if files == 0 {
            return Err(brought::NoSources.into());
        }
        let project = self.index_folder(&folder, Some(&name)).await?;
        std::fs::write(&done, stamp)?;
        drop(lock);
        Ok(project)
    }

    pub(super) async fn index_folder(&self, folder: &Path, name: Option<&str>) -> Result<String> {
        let input = match name {
            Some(name) => json!({"repo_path": folder, "mode": "full", "name": name}),
            None => json!({"repo_path": folder, "mode": "full"}),
        };
        // The graph program needs many GB for a large folder, such as a standard library. Several of them
        // at once can fill the memory, also from several scratchcrew processes, so a large folder waits for a
        // free slot.
        let _slot = if copy::is_large(folder) { Some(copy::big_slot(&self.layout().state()).await?) } else { None };
        let answer = self.graph("index_repository", input).await?;
        let made = Made::deserialize(&answer).ok().and_then(|made| made.project.0);
        made.with_context(|| format!("indexing {} failed: {answer}", folder.display()))
    }
}
