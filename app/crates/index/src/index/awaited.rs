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
use super::search::{Holders, Search};
use super::{Catalog, Indexer, entry_of, read_json, short};

const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// What a lookup got from the libraries that were not in the index.
#[derive(Default)]
pub(super) struct Gained {
    /// The projects that this lookup added.
    pub scopes: Vec<Scope>,
    notes: Vec<String>,
    /// A library that can have the name is not covered, so the name can be right.
    pub is_open: bool,
    /// The libraries that can have the name, that this lookup left out, and that no job indexes now.
    left: usize,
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

/// Searches in a thread of its own, because it reads many files.
async fn in_thread(search: &mut Search, look: impl FnOnce(&mut Search) -> Holders + Send + 'static) -> Holders {
    let mut own = search.clone();
    match tokio::task::spawn_blocking(move || (look(&mut own), own)).await {
        Ok((holders, own)) => {
            *search = own;
            holders
        }
        Err(e) => {
            tracing::debug!("the search of the libraries stopped: {e}");
            Holders::default()
        }
    }
}

impl Indexer {
    /// Adds the libraries to the index that can have `name`, and says what became of them. The
    /// one rule of `code_find` and `code_lookup`. `wanted` is the name with what the caller put in front of it, such as its module. `known` keeps the libraries of the build for the next name. With
    /// `answer_within`, a job that takes longer goes on after the answer, and the note says so.
    pub(super) async fn index_holders(self: &Arc<Self>, catalog: &Catalog, scopes: &[Scope], (name, wanted): (&str, &str), known: &mut Option<Vec<Library>>) -> Gained {
        let mut gained = Gained { seen: scopes.iter().map(|scope| scope.project.clone()).collect(), ..Default::default() };
        let mut search = Search::new(self.cache.join("absent").join(self.related_file(catalog).file_name().unwrap_or_default()), name, wanted);
        if let Ok(false) = self.from_job(catalog, name, &mut search, &mut gained).await {
            // The list for workers can lack what only the user downloaded, so the list of the job counts here too.
            let job = read_json::<Related>(&self.related_file(catalog)).unwrap_or_default().job;
            let (lister, tree) = job.place(self, &catalog.root);
            if known.is_none() {
                let (libraries, problems) = lister.libraries(&tree, None).await;
                for problem in problems {
                    tracing::debug!("no other libraries for {name}: {problem}");
                }
                *known = Some(libraries);
            }
            // An earlier lookup can have tried a library, and its index failed.
            let failed = |library: &Library| catalog.related.iter().any(|entry| entry.note.is_some() && is_of(entry, library));
            let others: Vec<Library> =
                known.iter().flatten().filter(|library| entry_of(library).note.is_none() && !gained.seen.contains(&library.project()) && !failed(library)).cloned().collect();
            let place = tree.clone();
            let found = in_thread(&mut search, move |search| search.others(others, &place)).await;
            let is_there = self.index_now(catalog, (lister, tree), found.libraries, name, &mut gained).await;
            let left = found.left + gained.left;
            if left > 0 && matches!(is_there, Ok(false)) {
                gained.leaves_open(format!("{left} libraries that this project uses are not searched for {name} yet. Look the name up again to go on with them."));
            }
        }
        search.keep();
        gained
    }

    /// Looks for the name in the libraries that the job still finds and indexes. True if one of them has it. Those that
    /// count as direct ones come first. The lookup indexes only the best ones, as the name can be a common word or a wrong one.
    async fn from_job(self: &Arc<Self>, catalog: &Catalog, name: &str, search: &mut Search, gained: &mut Gained) -> Result<bool, Late> {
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
            let mut holders = self.best(&related, &related.waiting, search, &gained.seen).await;
            if holders.libraries.is_empty() {
                let planned = self.best(&related, &related.planned, search, &gained.seen).await;
                holders = Holders { left: holders.left + planned.left, ..planned };
            }
            if !holders.libraries.is_empty() {
                if self.index_now(catalog, (related.job.indexer(self), related.job.tree.clone()), holders.libraries, name, gained).await? {
                    return Ok(true);
                }
                continue;
            }
            if related.listed {
                match holders.left {
                    0 => {}
                    left if running(&file) => gained.leaves_open(format!("{left} more libraries can have the name {name}, and the index still gets them.")),
                    left => gained.left = left,
                }
                gained.seen.extend(related.planned.iter().map(Library::project));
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
            if has_ended && !read_json::<Related>(&file).is_some_and(|related| related.listed) {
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

    /// The best ones of these libraries of the job.
    async fn best(&self, related: &Related, libraries: &[Library], search: &mut Search, seen: &HashSet<String>) -> Holders {
        let programs = self.providers.find();
        let provider = |library: &Library| {
            let entry = related.brought.iter().chain(&related.entries).find(|entry| is_of(entry, library))?;
            programs.iter().find(|program| program.name() == entry.provider).cloned()
        };
        let waiting = libraries.iter().filter(|library| !seen.contains(&library.project()));
        let waiting: Vec<Library> = waiting.map(|library| Library { provider: provider(library), ..library.clone() }).collect();
        let tree = related.job.tree.clone();
        in_thread(search, move |search| search.waiting(waiting, &tree)).await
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
