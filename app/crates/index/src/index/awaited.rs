//! A lookup of a name that no project of the index has. This module owns the rule: the name can be in a library that
//! the project uses and that the index does not hold yet. The lookup indexes that library itself and does not wait
//! until the job in the background (`super::related`) reaches it. Each library is indexed once, whoever is first.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::known::Known;
use super::lookup::{Scope, scopes};
use super::one_library::{self, Job};
use super::provider::Library;
use super::related::{Related, is_of, running};
use super::types_in::{has_type, words};
use super::{Catalog, Indexer, read_json, short};

/// How many libraries a lookup indexes at once.
const MOST: usize = 2;
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// What a lookup got from the libraries that were not in the index.
#[derive(Default)]
pub(super) struct Gained {
    /// The projects that this lookup added.
    pub scopes: Vec<Scope>,
    notes: Vec<String>,
    /// A library that can have the name is not covered, so the name can be right.
    pub is_open: bool,
    /// The projects that the lookup knows or tried already.
    seen: HashSet<String>,
}

impl Gained {
    pub(super) fn note(&self) -> Option<String> {
        (!self.notes.is_empty()).then(|| self.notes.join(" "))
    }

    fn leaves_open(&mut self, note: String) {
        self.notes.push(note);
        self.is_open = true;
    }
}

/// The time of the lookup is over.
struct Late;

impl Indexer {
    /// Adds the libraries to the index that can have `name`, and says what became of them. The
    /// one rule of `code_find` and `code_lookup`. `known` keeps the libraries of the build for the next name. With
    /// `answer_within`, a job that takes longer goes on after the answer, and the note says so.
    pub(super) async fn index_holders(self: &Arc<Self>, catalog: &Catalog, scopes: &[Scope], name: &str, known: &mut Option<Vec<Library>>) -> Gained {
        let mut gained = Gained { seen: scopes.iter().map(|scope| scope.project.clone()).collect(), ..Default::default() };
        if let Ok(false) = self.from_brought(catalog, name, &mut gained).await {
            if known.is_none() {
                *known = Some(self.libraries(&catalog.root, None).await.0);
            }
            // An earlier lookup can have tried a library, and its index failed.
            let failed = |library: &Library| catalog.related.iter().any(|entry| entry.note.is_some() && is_of(entry, library));
            let holders = known.iter().flatten().filter(|library| !gained.seen.contains(&library.project()) && !failed(library) && has_type(library, name));
            let holders: Vec<Library> = holders.take(MOST).cloned().collect();
            if let Err(Late) = self.index_now(catalog, (self.clone(), catalog.root.clone()), holders, name, &mut gained).await {
                tracing::debug!("the lookup of {name} ended before its library was indexed");
            }
        }
        gained
    }

    /// Looks for the name in the libraries that count as direct ones, while the job still finds and indexes them. True
    /// if one of them has it.
    async fn from_brought(self: &Arc<Self>, catalog: &Catalog, name: &str, gained: &mut Gained) -> Result<bool, Late> {
        let file = self.related_file(catalog);
        let mut job = None;
        loop {
            let related: Related = read_json(&file).unwrap_or_default();
            // The job goes on while this lookup looks.
            let now = scopes(&[self.with_related(catalog.clone())]);
            let new: Vec<Scope> = now.into_iter().filter(|scope| gained.seen.insert(scope.project.clone())).collect();
            if self.adds(new, name, gained).await {
                return Ok(true);
            }
            let holders = self.best(&related, name, &gained.seen).await;
            if !holders.is_empty() {
                if self.index_now(catalog, (related.job.indexer(self), related.job.tree.clone()), holders, name, gained).await? {
                    return Ok(true);
                }
                continue;
            }
            if related.brought_complete {
                return Ok(false);
            }
            let has_ended = match &mut job {
                None if running(&file) => false,
                None => {
                    job = self.start_related(&catalog.root);
                    job.is_none()
                }
                Some(started) => started.has_ended() && !running(&file),
            };
            // The job can have written its last result after the look at the file.
            if has_ended && !read_json::<Related>(&file).is_some_and(|related| related.brought_complete) {
                gained.leaves_open("The job that finds the libraries behind those of this project stopped, so some of them are not searched.".into());
                return Ok(false);
            }
            if self.time_left().is_some_and(|left| left.is_zero()) {
                gained.leaves_open("The index still gets libraries that this project uses, so this answer does not cover all of them. Look the name up again in a minute.".into());
                return Err(Late);
            }
            tokio::time::sleep(self.time_left().map_or(LOOK_AGAIN, |left| left.min(LOOK_AGAIN))).await;
        }
    }

    /// The waiting libraries with the most places of the name. One with a type of this name comes first.
    async fn best(&self, related: &Related, name: &str, seen: &HashSet<String>) -> Vec<Library> {
        let programs = self.providers.find();
        let provider = |library: &Library| {
            let entry = related.brought.iter().find(|entry| is_of(entry, library))?;
            programs.iter().find(|program| program.name() == entry.provider).cloned()
        };
        let waiting = related.waiting.iter().filter(|library| !seen.contains(&library.project()));
        let waiting: Vec<Library> = waiting.map(|library| Library { provider: provider(library), ..library.clone() }).collect();
        let (name, tree) = (name.to_string(), related.job.tree.clone());
        let looked = tokio::task::spawn_blocking(move || {
            let count = |library: Library| (if has_type(&library, &name) { usize::MAX } else { words(&library, &tree, &name) }, library);
            let mut counted: Vec<(usize, Library)> = waiting.into_iter().map(count).filter(|(count, _)| *count > 0).collect();
            counted.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
            counted.into_iter().take(MOST).map(|(_, library)| library).collect()
        });
        looked.await.unwrap_or_default()
    }

    /// Takes these projects into the answer. True if one of them has the name.
    async fn adds(self: &Arc<Self>, new: Vec<Scope>, name: &str, gained: &mut Gained) -> bool {
        let found = self.named(&new, name, name, false).await;
        gained.scopes.extend(new);
        found.iter().any(|(_, named)| named.rows.iter().any(|row| row.name == name))
    }

    /// Indexes these libraries now, with the indexer and for the work tree of the list that names them, and keeps them in the list of the work tree. True if one of them has the name.
    async fn index_now(self: &Arc<Self>, catalog: &Catalog, of: (Arc<Indexer>, PathBuf), holders: Vec<Library>, name: &str, gained: &mut Gained) -> Result<bool, Late> {
        if holders.is_empty() {
            return Ok(false);
        }
        gained.seen.extend(holders.iter().map(Library::project));
        let all = holders.iter().map(Library::project).collect::<Vec<_>>().join(", ");
        let ((me, tree), file) = (of, self.related_file(catalog));
        let job = tokio::spawn(async move { me.index_and_keep(&tree, &file, holders).await });
        let done = match self.time_left() {
            Some(limit) => match tokio::time::timeout(limit, job).await {
                Ok(done) => done,
                Err(_elapsed) => {
                    gained.leaves_open(format!(
                        "The library {all} can have the name {name} and is being indexed now, so this answer does not cover it. Look the name up again in a minute."
                    ));
                    return Err(Late);
                }
            },
            None => job.await,
        };
        let results = match done.map_err(anyhow::Error::from).and_then(|results| results) {
            Ok(results) => results,
            Err(e) => {
                gained.leaves_open(format!("the library {all} can have the name {name}, but its index failed: {}.", short(&format!("{e:#}"))));
                return Ok(false);
            }
        };
        let indexed: Vec<String> = results.iter().filter_map(|(_, indexed)| indexed.as_ref().ok().cloned()).collect();
        if !indexed.is_empty() {
            gained.notes.push(format!("indexed the library {} for this name.", indexed.join(", ")));
        }
        for (project, problem) in results.iter().filter_map(|(project, indexed)| Some((project, indexed.as_ref().err()?))) {
            gained.leaves_open(format!("the library {project} can have the name {name}, but its index failed: {}.", short(&format!("{problem:#}"))));
        }
        let new = scopes(&[self.with_related(catalog.clone())]).into_iter().filter(|scope| indexed.contains(&scope.project)).map(|scope| Scope { rank: 0, ..scope }).collect();
        Ok(self.adds(new, name, gained).await)
    }

    /// The project of each library, with what became of it.
    async fn index_and_keep(self: &Arc<Self>, tree: &Path, file: &Path, libraries: Vec<Library>) -> anyhow::Result<Vec<(String, anyhow::Result<String>)>> {
        let projects: Vec<String> = libraries.iter().map(Library::project).collect();
        let jobs = libraries.into_iter().enumerate().map(|(at, library)| Job { at, library, again: false }).collect();
        let results = self
            .index_each(tree, jobs, Known::default(), &one_library::turns(), |library, indexed| Related::change(file, |related| related.keep(library, indexed)).map(drop))
            .await?;
        Ok(results.into_iter().filter_map(|(at, indexed)| Some((projects.get(at)?.clone(), indexed))).collect())
    }
}
