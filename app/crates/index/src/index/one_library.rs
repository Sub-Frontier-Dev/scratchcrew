//! The index of single libraries: their files come into a folder of the cache, and the graph program reads them there.
//! This module owns how many of them run at once.

use std::path::Path;
use std::sync::Arc;
use std::task::Poll;

use anyhow::{Context, Result};
use scratchcrew_base::flock::{self, Held};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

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

/// The place of one library among those that run at once. A library that only waits for something gives its place
/// away, so that others go on.
pub(super) struct Turn(Option<(Arc<Semaphore>, OwnedSemaphorePermit)>);

impl Turn {
    /// For a caller that indexes one library beside all others, such as a lookup.
    pub(super) fn free() -> Turn {
        Turn(None)
    }

    async fn take(of: &Arc<Semaphore>) -> Turn {
        Turn(of.clone().acquire_owned().await.ok().map(|permit| (of.clone(), permit)))
    }

    /// Gives the place away while `wait` is not ready. If nothing is in the way, the place stays.
    async fn pause<T>(&mut self, wait: impl Future<Output = T>) -> T {
        let mut wait = std::pin::pin!(wait);
        if let Poll::Ready(ready) = std::future::poll_fn(|context| Poll::Ready(wait.as_mut().poll(context))).await {
            return ready;
        }
        let of = self.0.take().map(|(of, _)| of);
        let waited = wait.await;
        if let Some(of) = of {
            *self = Turn::take(&of).await;
        }
        waited
    }
}

/// The places of one caller.
pub(super) fn turns() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(AT_ONCE))
}

async fn lock(path: &Path) -> Result<Held> {
    if let Some(held) = Held::try_take(flock::open(path)?)? {
        return Ok(held);
    }
    let file = flock::open(path)?;
    Ok(tokio::task::spawn_blocking(move || Held::wait(file)).await??)
}

impl Indexer {
    /// Index these libraries in their order, as many at once as `turns` has places. `done` gets each result at once.
    pub(super) async fn index_each(
        self: &Arc<Self>,
        tree: &Path,
        jobs: Vec<Job>,
        known: Known,
        turns: &Arc<Semaphore>,
        done: impl Fn(&Library, &Result<String>) -> Result<()>,
    ) -> Result<Vec<(usize, Result<String>)>> {
        let (known, reach) = (Arc::new(known), Arc::new(self.reach_for(tree).await?));
        let mut running = tokio::task::JoinSet::new();
        let mut results = Vec::new();
        let mut jobs = jobs.into_iter().peekable();
        loop {
            tokio::select! {
                biased;
                turn = Turn::take(turns), if jobs.peek().is_some() => {
                    let (mut turn, Some(Job { at, library, again })) = (turn, jobs.next()) else { continue };
                    let (me, known, tree, reach) = (self.clone(), known.clone(), tree.to_path_buf(), reach.clone());
                    running.spawn(async move {
                        let indexed = me.index_library(&tree, &library, &known, again, &reach, &mut turn).await;
                        (at, library, indexed)
                    });
                }
                Some(finished) = running.join_next() => {
                    let (at, library, indexed) = finished?;
                    done(&library, &indexed)?;
                    results.push((at, indexed));
                }
                else => break,
            }
        }
        results.sort_by_key(|(at, _)| *at);
        Ok(results)
    }

    /// Starts the index of the standard libraries that this computer has already and that the build takes for certain. A
    /// wrong one would keep the right one waiting, because only one large graph is made at a time. Their graphs are the largest ones,
    /// and the build tool, which gives the list, uses little of this computer while it downloads. The providers keep
    /// files in one folder for each work tree, so this list comes before the one of the build tool, not beside it. The
    /// result does not count: the build asks for the same libraries again and then finds them done, or reports the failure.
    pub(super) async fn start_standard(self: &Arc<Self>, tree: &Path, turns: &Arc<Semaphore>) {
        let (libraries, _) = self.libraries(tree, None).await;
        let is_here = |library: &Library| library.standard && !library.guessed && library.missing.is_none();
        let jobs = libraries.into_iter().filter(is_here).enumerate().map(|(at, library)| Job { at, library, again: false }).collect();
        let (me, tree, turns) = (self.clone(), tree.to_path_buf(), turns.clone());
        tokio::spawn(async move {
            if let Err(e) = me.index_each(&tree, jobs, Known::default(), &turns, |_, _| Ok(())).await {
                tracing::debug!("the standard libraries wait for the build: {e:#}");
            }
        });
    }

    pub(super) async fn index_library(&self, tree: &Path, library: &Library, known: &Known, again: bool, reach: &copy::Reach, turn: &mut Turn) -> Result<String> {
        let name = library.project();
        let layout = self.layout();
        let folder = layout.copy(cache::Copy::Library, &name);
        // Two workers can start at the same time.
        let lock = turn.pause(lock(&layout.lock(cache::Copy::Library, &name))).await?;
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
        let project = self.index_folder(&folder, Some(&name), turn).await?;
        std::fs::write(&done, stamp)?;
        drop(lock);
        Ok(project)
    }

    pub(super) async fn index_folder(&self, folder: &Path, name: Option<&str>, turn: &mut Turn) -> Result<String> {
        let input = match name {
            Some(name) => json!({"repo_path": folder, "mode": "full", "name": name}),
            None => json!({"repo_path": folder, "mode": "full"}),
        };
        // The graph program needs many GB for a large folder, such as a standard library. Several of them
        // at once can fill the memory, also from several scratchcrew processes, so a large folder waits for a
        // free slot.
        let _slot = if copy::is_large(folder) { Some(turn.pause(copy::big_slot(&self.layout().state())).await?) } else { None };
        let answer = self.graph("index_repository", input).await?;
        let made = Made::deserialize(&answer).ok().and_then(|made| made.project.0);
        made.with_context(|| format!("indexing {} failed: {answer}", folder.display()))
    }
}
