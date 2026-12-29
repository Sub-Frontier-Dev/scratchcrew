//! The libraries that a library without code brings, such as the parts of a starter or of a metapackage. This
//! module owns the rule: if the project names a library that holds no code, it uses the code of the libraries
//! behind it, so these count as direct ones too. The index sees what holds no code, or the provider says it.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use super::known::Known;
use super::provider::{self, Library, Program};
use super::related::in_turn;
use super::{AT_ONCE, Entry, Indexer, copy, entry_of, short};

/// How many libraries come into the index at most because of this rule. A build waits for them. The job for
/// related libraries gets the next ones. Libraries without code cost nothing, so they do not count.
const MOST: usize = 120;

/// The kinds of the graph program that are no code of a library that a project could call. A kind that is not in
/// this list counts as code.
const NO_CODE: [&str; 14] = ["Project", "Branch", "Folder", "File", "Package", "Module", "Namespace", "Section", "Variable", "Constant", "Interface", "Type", "Enum", "Import"];

/// The answer of the graph program about the kinds of names in a project.
#[derive(Deserialize)]
struct Schema {
    node_labels: Vec<Kind>,
}

#[derive(Deserialize)]
struct Kind {
    label: String,
    count: u64,
}

impl Schema {
    fn has_code(&self) -> bool {
        self.node_labels.is_empty() || self.node_labels.iter().any(|kind| kind.count > 0 && !NO_CODE.contains(&kind.label.as_str()))
    }
}

/// A library had no file that the index takes.
#[derive(Debug)]
pub(super) struct NoSources;

impl std::fmt::Display for NoSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no source files")
    }
}

impl std::error::Error for NoSources {}

/// A library to index: its place in the list, and whether it is built again.
pub(super) struct Job {
    pub(super) at: usize,
    pub(super) again: bool,
}

/// The libraries of a work tree, each with its entry.
pub(super) struct Listed {
    pub(super) libraries: Vec<Library>,
    pub(super) entries: Vec<Entry>,
    pub(super) known: Arc<Known>,
    pub(super) reach: Arc<copy::Reach>,
}

impl Listed {
    /// Adds the libraries that `owner` libraries use, and gives the jobs for those that the index lacks.
    fn add(&mut self, found: Vec<Library>, left: &mut usize) -> Vec<Job> {
        let mut jobs = Vec::new();
        for library in in_turn(found) {
            if *left == 0 {
                break;
            }
            let project = library.project();
            let at = match self.libraries.iter().position(|known| known.project() == project) {
                Some(at) if self.entries.get(at).is_none_or(|entry| entry.direct) => continue,
                Some(at) => {
                    // The provider can have got the sources after it gave the list.
                    if let (Some(known), Some(entry)) = (self.libraries.get_mut(at), self.entries.get_mut(at))
                        && entry.note.is_some()
                    {
                        (*entry, *known) = (entry_of(&library), library.clone());
                    }
                    at
                }
                None => {
                    self.entries.push(entry_of(&library));
                    self.libraries.push(library.clone());
                    self.entries.len() - 1
                }
            };
            let Some(entry) = self.entries.get_mut(at) else { continue };
            (entry.direct, entry.near) = (true, library.near);
            if entry.project.is_none() && entry.note.is_none() {
                *left -= 1;
                jobs.push(Job { at, again: false });
            }
        }
        jobs
    }

    fn library(&self, at: usize) -> Option<&Library> {
        self.libraries.get(at)
    }
}

impl Indexer {
    /// Index these libraries, several at once.
    pub(super) async fn index_each(self: &Arc<Self>, tree: &Path, listed: &mut Listed, jobs: Vec<Job>) -> Result<()> {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut running = tokio::task::JoinSet::new();
        for Job { at, again } in jobs {
            let Some(library) = listed.library(at).cloned() else { continue };
            let (me, known, limit, tree, reach) = (self.clone(), listed.known.clone(), limit.clone(), tree.to_path_buf(), listed.reach.clone());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                (at, me.index_library(&tree, &library, &known, again, &reach).await)
            });
        }
        while let Some(finished) = running.join_next().await {
            let (at, result) = finished?;
            let Some(entry) = listed.entries.get_mut(at) else { continue };
            match result {
                Ok(project) => entry.project = Some(project),
                Err(e) => {
                    entry.note = Some(short(&format!("{e:#}")));
                    if let Some(library) = listed.libraries.get_mut(at) {
                        library.without_code |= e.is::<NoSources>();
                        entry.without_code = library.without_code;
                    }
                }
            }
        }
        Ok(())
    }

    /// Index what the direct libraries without code bring, over several levels. Gives the providers that failed.
    pub(super) async fn bring_used(self: &Arc<Self>, tree: &Path, build_in: Option<&Path>, listed: &mut Listed) -> Result<Vec<String>> {
        let (mut looked, mut left, mut problems) = (HashSet::new(), MOST, Vec::new());
        while left > 0 {
            let new: Vec<usize> =
                (0..listed.entries.len()).filter(|at| listed.entries.get(*at).is_some_and(|e| e.direct && !e.standard && !e.resolved) && looked.insert(*at)).collect();
            let owners = self.without_code(listed, new).await?;
            if owners.is_empty() {
                break;
            }
            let found = self.used_by(tree, build_in, listed, &owners, &mut problems).await;
            tell(listed, &owners, &found);
            let jobs = listed.add(found, &mut left);
            self.index_each(tree, listed, jobs).await?;
        }
        Ok(problems)
    }

    /// Those of the libraries `at` that hold no code.
    async fn without_code(self: &Arc<Self>, listed: &Listed, at: Vec<usize>) -> Result<Vec<usize>> {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut running = tokio::task::JoinSet::new();
        for at in at {
            let is_told = listed.library(at).is_some_and(|library| library.without_code);
            let project = listed.entries.get(at).and_then(|entry| entry.project.clone());
            let (me, limit) = (self.clone(), limit.clone());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                let is_bare = match project {
                    Some(project) => me.has_no_code(&project).await,
                    None => is_told,
                };
                is_bare.then_some(at)
            });
        }
        let mut found = Vec::new();
        while let Some(finished) = running.join_next().await {
            found.extend(finished?);
        }
        found.sort_unstable();
        Ok(found)
    }

    /// A graph that cannot be read counts as one with code, so that a fault brings nothing into the index.
    async fn has_no_code(&self, project: &str) -> bool {
        let answer = self.graph("get_graph_schema", json!({ "project": project })).await;
        answer.ok().and_then(|answer| Schema::deserialize(answer).ok()).is_some_and(|schema| !schema.has_code())
    }

    async fn used_by(&self, tree: &Path, build_in: Option<&Path>, listed: &Listed, owners: &[usize], problems: &mut Vec<String>) -> Vec<Library> {
        let mut of_provider: BTreeMap<String, (&Program, Vec<&Library>)> = BTreeMap::new();
        for library in owners.iter().filter_map(|at| listed.library(*at)) {
            let Some(program) = &library.provider else { continue };
            of_provider.entry(program.name()).or_insert_with(|| (program, Vec::new())).1.push(library);
        }
        let mut found = Vec::new();
        for (name, (program, owners)) in of_provider {
            match provider::used_by(program, tree, &owners, &self.call(program, tree, build_in).await).await {
                Ok(used) => found.extend(used.into_iter().filter(|library| library.is_library())),
                Err(e) => problems.push(format!("provider {name}: {e:#}")),
            }
        }
        found
    }
}

/// The note of a library without code names those that it brings, as an agent can ask for it by its name.
fn tell(listed: &mut Listed, owners: &[usize], found: &[Library]) {
    for at in owners {
        let Some(entry) = listed.entries.get_mut(*at).filter(|entry| entry.project.is_none()) else { continue };
        let mut used: Vec<&Library> = found.iter().filter(|library| library.near.as_ref() == Some(&entry.name)).collect();
        // The note is short, so the ones with code come first.
        used.sort_by_key(|library| library.without_code);
        let used: Vec<&str> = used.into_iter().map(|library| library.name.as_str()).collect();
        if !used.is_empty() {
            entry.note = Some(short(&format!("it has no code for the index and brings other libraries, such as {}", used.join(", "))));
        }
    }
}
